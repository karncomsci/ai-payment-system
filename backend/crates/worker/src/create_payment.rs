//! Post-commit `create_payment` outbox processor and `UNKNOWN` recovery (T022).
//!
//! Safety invariants:
//! - Claims `create_payment` outbox jobs via `FOR UPDATE SKIP LOCKED` and commits the lease
//!   before performing any MCP or provider network call.
//! - If a job has been attempted before (`attempts > 1`) or the payment attempt is `UNKNOWN`,
//!   the worker inquiries the provider by `merchant_ref` before considering a create retry.
//! - Only if inquiry proves the provider has no record (`Ok(None)`) is create retried using
//!   the original committed `intent_id` / `idempotency_key` / `merchant_ref`.
//! - If inquiry fails or cannot prove provider state, the attempt is kept in `UNKNOWN` and
//!   create is NOT resent.
//! - Every provider response is strictly validated (order, merchant reference, amount,
//!   currency, method, expiry <= reservation deadline, and artifact type / HTTPS origin)
//!   before persisting to `payment_attempts`.

use std::{
    future::Future,
    path::{Path, PathBuf},
};

use ai_orchestrator::mcp::{McpHost, McpHostError};
use application::payment_creation::PaymentJobClaim;
use chrono::{DateTime, Duration, Utc};
use domain::payment::PaymentMethod;
use infrastructure::{
    jobs::{Job, JobError, JobKind, claim_outbox_job_of_kind, complete_job, fail_job},
    mock_payment::{
        MockArtifact, MockPayment, MockPaymentError, MockPaymentProvider, MockPaymentStatus,
    },
};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

/// Configuration for the `create_payment` worker processor.
#[derive(Clone, Debug)]
pub struct CreatePaymentConfig {
    pub checkout_origin: String,
    pub lease_duration: Duration,
    pub retry_delay: Duration,
    pub max_attempts: i32,
}

impl CreatePaymentConfig {
    pub fn new(checkout_origin: impl Into<String>) -> Self {
        Self {
            checkout_origin: checkout_origin.into(),
            lease_duration: Duration::minutes(2),
            retry_delay: Duration::seconds(15),
            max_attempts: 5,
        }
    }
}

/// Payload stored in `outbox_jobs.payload` for `kind = 'create_payment'`.
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct CreatePaymentPayload {
    pub intent_id: Uuid,
}

/// Committed checkout/payment binding loaded after the job lease is committed.
#[derive(Clone, Debug)]
pub struct CommittedPaymentJob {
    pub job_id: Uuid,
    pub attempts: i32,
    pub intent_id: Uuid,
    pub order_id: Uuid,
    pub confirmation_ref: Uuid,
    pub merchant_ref: String,
    pub idempotency_key: Uuid,
    pub amount_minor: i64,
    pub currency: String,
    pub method: PaymentMethod,
    pub order_status: String,
    pub attempt_id: Uuid,
    pub attempt_status: String,
    pub attempt_provider_ref: Option<String>,
    pub attempt_created_at: DateTime<Utc>,
    pub reservation_deadline: Option<DateTime<Utc>>,
    pub checked_at: DateTime<Utc>,
}

/// Normalized payment data returned by MCP creation or provider inquiry.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderPayment {
    pub provider_ref: Uuid,
    pub merchant_ref: String,
    pub order_id: Uuid,
    pub amount_minor: i64,
    pub currency: String,
    pub method: PaymentMethod,
    pub status: MockPaymentStatus,
    pub artifact: Option<MockArtifact>,
    pub expires_at: DateTime<Utc>,
}

impl From<MockPayment> for ProviderPayment {
    fn from(payment: MockPayment) -> Self {
        Self {
            provider_ref: payment.provider_ref,
            merchant_ref: payment.merchant_ref,
            order_id: payment.order_id,
            amount_minor: payment.amount_minor,
            currency: payment.currency.to_owned(),
            method: payment.method,
            status: payment.status,
            artifact: payment.artifact,
            expires_at: payment.expires_at,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum GatewayError {
    #[error("provider or MCP request timed out")]
    Timeout,
    #[error("provider or MCP service unavailable: {0}")]
    Unavailable(String),
    #[error("malformed response from payment gateway: {0}")]
    Protocol(String),
}

/// Abstraction over MCP payment creation and provider inquiry so tests can inject
/// timeouts, crashes, and tampered responses while production uses real stdio MCP.
pub trait PaymentGateway {
    fn create(
        &self,
        claim: PaymentJobClaim,
        binding: &CommittedPaymentJob,
    ) -> impl Future<Output = Result<ProviderPayment, GatewayError>> + Send;

    fn inquire(
        &self,
        merchant_ref: &str,
        now: DateTime<Utc>,
    ) -> impl Future<Output = Result<Option<ProviderPayment>, GatewayError>> + Send;
}

/// Production gateway: creates payments through the scoped `mcp-server --payment-worker`
/// stdio subprocess and recovers ambiguous state via `MockPaymentProvider::inquire`.
pub struct McpPaymentGateway {
    mcp_server_bin: PathBuf,
    database_url: String,
    checkout_origin: String,
    provider: MockPaymentProvider,
}

impl McpPaymentGateway {
    pub fn new(
        pool: PgPool,
        mcp_server_bin: impl Into<PathBuf>,
        database_url: impl Into<String>,
        checkout_origin: impl Into<String>,
    ) -> Result<Self, MockPaymentError> {
        let checkout_origin = checkout_origin.into();
        let provider = MockPaymentProvider::new(pool, &checkout_origin)?;
        Ok(Self {
            mcp_server_bin: mcp_server_bin.into(),
            database_url: database_url.into(),
            checkout_origin,
            provider,
        })
    }

    pub fn mcp_server_bin(&self) -> &Path {
        &self.mcp_server_bin
    }
}

impl PaymentGateway for McpPaymentGateway {
    async fn create(
        &self,
        claim: PaymentJobClaim,
        binding: &CommittedPaymentJob,
    ) -> Result<ProviderPayment, GatewayError> {
        let host = McpHost::payment_worker(
            &self.mcp_server_bin,
            &self.database_url,
            &self.checkout_origin,
            claim,
        )
        .await
        .map_err(map_mcp_error)?;

        let tool_name = match binding.method {
            PaymentMethod::Link => "create_payment_link",
            PaymentMethod::PromptpayQr => "create_promptpay_qr",
            PaymentMethod::Stripe | PaymentMethod::StripePromptpay => {
                return Err(GatewayError::Protocol("Stripe is not a mock method".into()));
            }
        };
        let args = json!({
            "order_id": binding.order_id,
            "confirmation_ref": binding.confirmation_ref,
        })
        .as_object()
        .expect("object arguments")
        .clone();

        let call_result = host.call_tool(tool_name, args).await;
        let _ = host.close().await;

        let result = call_result.map_err(map_mcp_error)?;
        if result.is_error == Some(true) {
            return Err(GatewayError::Unavailable(
                "MCP tool returned an error result".into(),
            ));
        }
        let content = result
            .structured_content
            .ok_or_else(|| GatewayError::Protocol("missing structured content".into()))?;
        parse_mcp_payment_response(&content)
    }

    async fn inquire(
        &self,
        merchant_ref: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<ProviderPayment>, GatewayError> {
        let found = self
            .provider
            .inquire(merchant_ref, now)
            .await
            .map_err(|err| match err {
                MockPaymentError::Timeout => GatewayError::Timeout,
                other => GatewayError::Unavailable(other.to_string()),
            })?;
        Ok(found.map(ProviderPayment::from))
    }
}

fn map_mcp_error(error: McpHostError) -> GatewayError {
    match error {
        McpHostError::Timeout => GatewayError::Timeout,
        McpHostError::Start => GatewayError::Unavailable("MCP host failed to start".into()),
        McpHostError::Request(err) => GatewayError::Unavailable(err.to_string()),
    }
}

fn parse_mcp_payment_response(value: &Value) -> Result<ProviderPayment, GatewayError> {
    #[derive(Deserialize)]
    struct RawResponse {
        provider_ref: Uuid,
        merchant_ref: String,
        order_id: Uuid,
        amount_minor: i64,
        currency: String,
        method: PaymentMethod,
        status: String,
        mode: String,
        expires_at: DateTime<Utc>,
        checkout_url: Option<String>,
        qr_ref: Option<String>,
    }

    let raw: RawResponse = serde_json::from_value(value.clone())
        .map_err(|err| GatewayError::Protocol(format!("invalid MCP payment payload: {err}")))?;
    if raw.mode != "mock" {
        return Err(GatewayError::Protocol("unexpected payment mode".into()));
    }
    let status = match raw.status.as_str() {
        "PENDING" => MockPaymentStatus::Pending,
        "SUCCEEDED" => MockPaymentStatus::Succeeded,
        "FAILED" => MockPaymentStatus::Failed,
        "EXPIRED" => MockPaymentStatus::Expired,
        "CANCELLED" => MockPaymentStatus::Cancelled,
        _ => return Err(GatewayError::Protocol("unknown provider status".into())),
    };
    let artifact = match (raw.checkout_url, raw.qr_ref) {
        (Some(checkout_url), None) => Some(MockArtifact::Link { checkout_url }),
        (None, Some(qr_ref)) => Some(MockArtifact::PromptpayQr { qr_ref }),
        (None, None) => None,
        (Some(_), Some(_)) => {
            return Err(GatewayError::Protocol(
                "response cannot contain both checkout_url and qr_ref".into(),
            ));
        }
    };

    Ok(ProviderPayment {
        provider_ref: raw.provider_ref,
        merchant_ref: raw.merchant_ref,
        order_id: raw.order_id,
        amount_minor: raw.amount_minor,
        currency: raw.currency,
        method: raw.method,
        status,
        artifact,
        expires_at: raw.expires_at,
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ValidationFailure {
    NilProviderRef,
    OrderMismatch,
    MerchantRefMismatch,
    AmountMismatch,
    CurrencyMismatch,
    MethodMismatch,
    ExpiryInvalid,
    ExpiryExceedsReservation,
    ArtifactMismatch,
    UntrustedCheckoutUrl,
}

#[derive(Debug, Eq, PartialEq)]
pub enum CreatePaymentOutcome {
    NoJob,
    AlreadyRecorded {
        attempt_id: Uuid,
        status: String,
    },
    Recorded {
        attempt_id: Uuid,
        provider_ref: Uuid,
        status: String,
        recovered_via_inquiry: bool,
    },
    Unknown {
        attempt_id: Uuid,
        retry_scheduled: bool,
    },
    ValidationRejected {
        attempt_id: Uuid,
        reason: ValidationFailure,
    },
    Rejected {
        attempt_id: Option<Uuid>,
        reason: &'static str,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum CreatePaymentError {
    #[error(transparent)]
    Job(#[from] JobError),
    #[error(transparent)]
    Provider(#[from] MockPaymentError),
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
}

/// Claim and process the next available `create_payment` outbox job.
pub async fn process_next_create_payment_job<G: PaymentGateway>(
    pool: &PgPool,
    gateway: &G,
    config: &CreatePaymentConfig,
) -> Result<CreatePaymentOutcome, CreatePaymentError> {
    let Some(job) = claim_outbox_job_of_kind::<CreatePaymentPayload>(
        pool,
        JobKind::CreatePayment,
        config.lease_duration,
        config.max_attempts,
    )
    .await?
    else {
        return Ok(CreatePaymentOutcome::NoJob);
    };

    process_claimed_create_payment_job(pool, gateway, config, job).await
}

/// Process an already-claimed `create_payment` job (whose lease is already committed).
pub async fn process_claimed_create_payment_job<G: PaymentGateway>(
    pool: &PgPool,
    gateway: &G,
    config: &CreatePaymentConfig,
    job: Job<CreatePaymentPayload>,
) -> Result<CreatePaymentOutcome, CreatePaymentError> {
    let origin_validator = MockPaymentProvider::new(pool.clone(), &config.checkout_origin)?;

    let Some(binding) = load_committed_binding(pool, &job).await? else {
        fail_job(pool, "outbox_jobs", job.id, None).await?;
        return Ok(CreatePaymentOutcome::Rejected {
            attempt_id: None,
            reason: "no committed payment binding for job",
        });
    };

    // If a previous run already persisted a post-creation state and crashed before
    // marking the outbox job COMPLETED, complete the job without calling the provider again.
    if binding.attempt_provider_ref.is_some()
        && binding.attempt_status != "CREATED"
        && binding.attempt_status != "UNKNOWN"
    {
        complete_job(pool, "outbox_jobs", job.id).await?;
        return Ok(CreatePaymentOutcome::AlreadyRecorded {
            attempt_id: binding.attempt_id,
            status: binding.attempt_status,
        });
    }

    let must_inquire_first = binding.attempts > 1
        || binding.attempt_status == "UNKNOWN"
        || binding.attempt_provider_ref.is_some();

    let (provider_payment, recovered_via_inquiry) = if must_inquire_first {
        match gateway
            .inquire(&binding.merchant_ref, binding.checked_at)
            .await
        {
            Ok(Some(existing)) => (existing, true),
            Ok(None) => {
                // Inquiry proved the provider does not have this merchant_ref.
                // Safe to create with the original idempotency_key only if still eligible.
                if !is_eligible_for_new_create(&binding) {
                    fail_job(pool, "outbox_jobs", job.id, None).await?;
                    return Ok(CreatePaymentOutcome::Rejected {
                        attempt_id: Some(binding.attempt_id),
                        reason: "order or reservation no longer eligible for creation",
                    });
                }
                match invoke_create(pool, gateway, config, &binding).await? {
                    CreateAttempt::Received(payment) => (payment, false),
                    CreateAttempt::Ambiguous(outcome) => return Ok(outcome),
                }
            }
            Err(_) => {
                // Cannot prove whether the provider accepted the request:
                // mark UNKNOWN and NEVER resend create.
                let outcome = mark_unknown_and_schedule(pool, config, &binding).await?;
                return Ok(outcome);
            }
        }
    } else {
        if !is_eligible_for_new_create(&binding) {
            fail_job(pool, "outbox_jobs", job.id, None).await?;
            return Ok(CreatePaymentOutcome::Rejected {
                attempt_id: Some(binding.attempt_id),
                reason: "order or reservation no longer eligible for creation",
            });
        }
        match invoke_create(pool, gateway, config, &binding).await? {
            CreateAttempt::Received(payment) => (payment, false),
            CreateAttempt::Ambiguous(outcome) => return Ok(outcome),
        }
    };

    if let Err(reason) = validate_provider_payment(&origin_validator, &binding, &provider_payment) {
        mark_unknown_and_stop(pool, binding.attempt_id, job.id).await?;
        return Ok(CreatePaymentOutcome::ValidationRejected {
            attempt_id: binding.attempt_id,
            reason,
        });
    }

    let saved_status = persist_verified_payment(pool, &binding, &provider_payment, job.id).await?;

    Ok(CreatePaymentOutcome::Recorded {
        attempt_id: binding.attempt_id,
        provider_ref: provider_payment.provider_ref,
        status: saved_status,
        recovered_via_inquiry,
    })
}

enum CreateAttempt {
    Received(ProviderPayment),
    Ambiguous(CreatePaymentOutcome),
}

async fn invoke_create<G: PaymentGateway>(
    pool: &PgPool,
    gateway: &G,
    config: &CreatePaymentConfig,
    binding: &CommittedPaymentJob,
) -> Result<CreateAttempt, CreatePaymentError> {
    let claim = PaymentJobClaim {
        job_id: binding.job_id,
        attempts: binding.attempts,
    };
    match gateway.create(claim, binding).await {
        Ok(payment) => Ok(CreateAttempt::Received(payment)),
        Err(_) => {
            let outcome = mark_unknown_and_schedule(pool, config, binding).await?;
            Ok(CreateAttempt::Ambiguous(outcome))
        }
    }
}

fn is_eligible_for_new_create(binding: &CommittedPaymentJob) -> bool {
    binding.order_status == "PENDING_PAYMENT"
        && matches!(
            binding.reservation_deadline,
            Some(deadline) if deadline > binding.checked_at
        )
}

fn validate_provider_payment(
    origin_validator: &MockPaymentProvider,
    binding: &CommittedPaymentJob,
    payment: &ProviderPayment,
) -> Result<(), ValidationFailure> {
    if payment.provider_ref.is_nil() {
        return Err(ValidationFailure::NilProviderRef);
    }
    if payment.order_id != binding.order_id {
        return Err(ValidationFailure::OrderMismatch);
    }
    if payment.merchant_ref != binding.merchant_ref {
        return Err(ValidationFailure::MerchantRefMismatch);
    }
    if payment.amount_minor != binding.amount_minor {
        return Err(ValidationFailure::AmountMismatch);
    }
    if payment.currency != binding.currency {
        return Err(ValidationFailure::CurrencyMismatch);
    }
    if payment.method != binding.method {
        return Err(ValidationFailure::MethodMismatch);
    }
    if payment.expires_at <= binding.attempt_created_at {
        return Err(ValidationFailure::ExpiryInvalid);
    }
    if let Some(deadline) = binding.reservation_deadline
        && payment.expires_at > deadline
    {
        return Err(ValidationFailure::ExpiryExceedsReservation);
    }

    match (binding.method, payment.status, &payment.artifact) {
        (
            PaymentMethod::Link,
            MockPaymentStatus::Pending,
            Some(MockArtifact::Link { checkout_url }),
        ) => {
            if !origin_validator.owns_checkout_url(
                checkout_url,
                binding.order_id,
                payment.provider_ref,
            ) {
                return Err(ValidationFailure::UntrustedCheckoutUrl);
            }
        }
        (
            PaymentMethod::PromptpayQr,
            MockPaymentStatus::Pending,
            Some(MockArtifact::PromptpayQr { qr_ref }),
        ) => {
            let expected = format!("TEST-PROMPTPAY-{}", payment.provider_ref);
            if qr_ref != &expected {
                return Err(ValidationFailure::ArtifactMismatch);
            }
        }
        (_, status, None) if status != MockPaymentStatus::Pending => {}
        _ => return Err(ValidationFailure::ArtifactMismatch),
    }

    Ok(())
}

async fn mark_unknown_and_schedule(
    pool: &PgPool,
    config: &CreatePaymentConfig,
    binding: &CommittedPaymentJob,
) -> Result<CreatePaymentOutcome, CreatePaymentError> {
    sqlx::query(
        "UPDATE payment_attempts
         SET status = 'UNKNOWN',
             updated_at = statement_timestamp()
         WHERE id = $1 AND status IN ('CREATED', 'UNKNOWN')",
    )
    .bind(binding.attempt_id)
    .execute(pool)
    .await?;

    let retry_scheduled = binding.attempts < config.max_attempts;
    let next_retry = if retry_scheduled {
        Some(Utc::now() + config.retry_delay)
    } else {
        None
    };
    fail_job(pool, "outbox_jobs", binding.job_id, next_retry).await?;

    Ok(CreatePaymentOutcome::Unknown {
        attempt_id: binding.attempt_id,
        retry_scheduled,
    })
}

async fn mark_unknown_and_stop(
    pool: &PgPool,
    attempt_id: Uuid,
    job_id: Uuid,
) -> Result<(), CreatePaymentError> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "UPDATE payment_attempts
         SET status = 'UNKNOWN',
             artifact = NULL,
             updated_at = statement_timestamp()
         WHERE id = $1 AND status IN ('CREATED', 'UNKNOWN')",
    )
    .bind(attempt_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE outbox_jobs
         SET state = 'FAILED',
             lease_until = NULL,
             next_run_at = NULL,
             updated_at = statement_timestamp()
         WHERE id = $1",
    )
    .bind(job_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

async fn persist_verified_payment(
    pool: &PgPool,
    binding: &CommittedPaymentJob,
    payment: &ProviderPayment,
    job_id: Uuid,
) -> Result<String, CreatePaymentError> {
    // Keep SUCCEEDED in UNKNOWN until the atomic settlement service (T023) records
    // settlements, PAID order status, and CONSUMED inventory in one transaction.
    let target_status = match payment.status {
        MockPaymentStatus::Pending => "PENDING",
        MockPaymentStatus::Failed => "FAILED",
        MockPaymentStatus::Expired => "EXPIRED",
        MockPaymentStatus::Cancelled => "CANCELLED",
        MockPaymentStatus::Succeeded => "UNKNOWN",
    };

    let artifact_json = match (&payment.status, &payment.artifact) {
        (MockPaymentStatus::Pending, Some(MockArtifact::Link { checkout_url })) => {
            Some(json!({ "checkout_url": checkout_url }))
        }
        (MockPaymentStatus::Pending, Some(MockArtifact::PromptpayQr { qr_ref })) => {
            Some(json!({ "qr_ref": qr_ref }))
        }
        _ => None,
    };

    let mut tx = pool.begin().await?;
    sqlx::query(
        "UPDATE payment_attempts
         SET provider_ref = $1,
             status = $2,
             artifact = $3,
             expiry = $4,
             verified_at = GREATEST(statement_timestamp(), created_at),
             updated_at = statement_timestamp()
         WHERE id = $5 AND status IN ('CREATED', 'UNKNOWN')",
    )
    .bind(payment.provider_ref.to_string())
    .bind(target_status)
    .bind(artifact_json)
    .bind(payment.expires_at)
    .bind(binding.attempt_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE outbox_jobs
         SET state = 'COMPLETED',
             lease_until = NULL,
             next_run_at = NULL,
             updated_at = statement_timestamp()
         WHERE id = $1",
    )
    .bind(job_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok(target_status.to_owned())
}

#[derive(FromRow)]
struct BindingRow {
    intent_id: Uuid,
    order_id: Uuid,
    confirmation_ref: Uuid,
    merchant_ref: String,
    idempotency_key: Uuid,
    amount_minor: i64,
    currency: String,
    method: String,
    order_status: String,
    attempt_id: Uuid,
    attempt_status: String,
    attempt_provider_ref: Option<String>,
    attempt_created_at: DateTime<Utc>,
    reservation_deadline: Option<DateTime<Utc>>,
    checked_at: DateTime<Utc>,
}

async fn load_committed_binding(
    pool: &PgPool,
    job: &Job<CreatePaymentPayload>,
) -> Result<Option<CommittedPaymentJob>, sqlx::Error> {
    let row: Option<BindingRow> = sqlx::query_as(
        "SELECT i.id AS intent_id,
                o.id AS order_id,
                c.confirmation_ref,
                i.merchant_ref,
                i.idempotency_key,
                o.amount_minor,
                o.currency,
                i.method,
                o.status AS order_status,
                p.id AS attempt_id,
                p.status AS attempt_status,
                p.provider_ref AS attempt_provider_ref,
                p.created_at AS attempt_created_at,
                held.expires_at AS reservation_deadline,
                statement_timestamp() AS checked_at
         FROM outbox_jobs j
         JOIN payment_intents i
           ON j.business_key = i.id::text
          AND i.id = $2
          AND i.mode = 'mock'
         JOIN orders o
           ON o.id = i.order_id
          AND o.generation = i.generation
         JOIN consents c
           ON c.id = i.consent_id
          AND c.order_id = o.id
          AND c.generation = i.generation
          AND c.method = i.method
          AND c.amount_minor = o.amount_minor
          AND c.currency = o.currency
         JOIN payment_attempts p
           ON p.intent_id = i.id
          AND p.order_id = o.id
          AND p.mode = i.mode
          AND p.provider = 'mock_provider'
         LEFT JOIN LATERAL (
             SELECT min(r.original_deadline) AS expires_at
             FROM order_items line
             LEFT JOIN inventory_reservations r
               ON r.order_id = line.order_id
              AND r.variant_id = line.variant_id
              AND r.qty = line.quantity
              AND r.state = 'HELD'
             WHERE line.order_id = o.id
             HAVING count(*) > 0 AND count(*) = count(r.variant_id)
         ) held ON true
         WHERE j.id = $1
           AND j.kind = 'create_payment'
           AND j.state = 'PROCESSING'
           AND j.attempts = $3",
    )
    .bind(job.id)
    .bind(job.payload.intent_id)
    .bind(job.attempts)
    .fetch_optional(pool)
    .await?;

    let Some(row) = row else {
        return Ok(None);
    };
    let method = match row.method.as_str() {
        "LINK" => PaymentMethod::Link,
        "PROMPTPAY_QR" => PaymentMethod::PromptpayQr,
        _ => {
            return Err(sqlx::Error::Protocol(
                "invalid payment method in payment_intents".into(),
            ));
        }
    };

    Ok(Some(CommittedPaymentJob {
        job_id: job.id,
        attempts: job.attempts,
        intent_id: row.intent_id,
        order_id: row.order_id,
        confirmation_ref: row.confirmation_ref,
        merchant_ref: row.merchant_ref,
        idempotency_key: row.idempotency_key,
        amount_minor: row.amount_minor,
        currency: row.currency,
        method,
        order_status: row.order_status,
        attempt_id: row.attempt_id,
        attempt_status: row.attempt_status,
        attempt_provider_ref: row.attempt_provider_ref,
        attempt_created_at: row.attempt_created_at,
        reservation_deadline: row.reservation_deadline,
        checked_at: row.checked_at,
    }))
}
