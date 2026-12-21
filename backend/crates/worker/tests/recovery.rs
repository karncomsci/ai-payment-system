//! T022 — Post-commit `create_payment` worker and `UNKNOWN` recovery tests (E11).

use std::{
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

use application::{
    cart::update_cart_item,
    checkout::{ConfirmCheckout, PaymentMethod, confirm_checkout, issue_checkout_action},
    identity::{ChannelBinding, Session, VerifiedIdentity},
    payment_creation::PaymentJobClaim,
    quote::{QuoteRequest, create_quote},
};
use chrono::{DateTime, Duration, Utc};
use infrastructure::{
    jobs::{JobKind, claim_outbox_job_of_kind, recover_expired_leases},
    mock_payment::{CreateMockPayment, MockArtifact, MockPaymentProvider, MockPaymentStatus},
};
use serde_json::Value;
use sqlx::{ConnectOptions, PgPool};
use uuid::Uuid;
use worker::create_payment::{
    CommittedPaymentJob, CreatePaymentConfig, CreatePaymentOutcome, CreatePaymentPayload,
    GatewayError, McpPaymentGateway, PaymentGateway, ProviderPayment, ValidationFailure,
    process_next_create_payment_job,
};

const ORIGIN: &str = "https://mock-shop.example.invalid";

struct CommittedCheckout {
    order_id: Uuid,
    intent_id: Uuid,
    attempt_id: Uuid,
    job_id: Uuid,
    merchant_ref: String,
    idempotency_key: Uuid,
    reservation_deadline: DateTime<Utc>,
}

async fn seed(pool: &PgPool) {
    sqlx::raw_sql(include_str!("../../../seeds/mock.sql"))
        .execute(pool)
        .await
        .unwrap();
}

async fn commit_checkout(pool: &PgPool, method: PaymentMethod) -> CommittedCheckout {
    let variant: Uuid = sqlx::query_scalar("SELECT id FROM variants WHERE sku = 'tee-black-m'")
        .fetch_one(pool)
        .await
        .unwrap();
    let owner = Uuid::new_v4();
    let session_id: Uuid = sqlx::query_scalar(
        "INSERT INTO sessions (owner_id, channel, cookie_hash, expires_at)
         VALUES ($1, 'WEB', sha256(uuid_send($1)), now() + interval '1 hour') RETURNING id",
    )
    .bind(owner)
    .fetch_one(pool)
    .await
    .unwrap();
    let cart_id: Uuid = sqlx::query_scalar(
        "INSERT INTO carts (session_id, owner_id, channel) VALUES ($1, $2, 'WEB') RETURNING id",
    )
    .bind(session_id)
    .bind(owner)
    .fetch_one(pool)
    .await
    .unwrap();
    let address_id: Uuid = sqlx::query_scalar(
        "INSERT INTO addresses (cart_id, owner_id, recipient, phone, address_line, postal_code, service_area)
         VALUES ($1, $2, 'Fixture buyer', '0812345678', 'Fixture address', '10110', 'bangkok') RETURNING id",
    )
    .bind(cart_id)
    .bind(owner)
    .fetch_one(pool)
    .await
    .unwrap();

    let session_str = session_id.to_string();
    let owner_str = owner.to_string();
    let now = std::time::SystemTime::now();
    let buyer = Session {
        id: &session_str,
        owner_id: &owner_str,
        binding: ChannelBinding::Web,
        expires_at: now + std::time::Duration::from_secs(60),
    };
    let principal = buyer
        .authorize(
            VerifiedIdentity {
                session_id: &session_str,
                binding: ChannelBinding::Web,
            },
            now,
        )
        .unwrap();

    let version = update_cart_item(pool, &principal, cart_id, variant, 2, 1)
        .await
        .unwrap();
    let quote = create_quote(
        pool,
        &principal,
        QuoteRequest {
            cart_id,
            cart_version: version,
            address_id,
            shipping_option: "STANDARD",
            coupon: None,
        },
        10,
    )
    .await
    .unwrap();
    let action_ref = issue_checkout_action(pool, &principal, quote.quote_id, quote.version, method)
        .await
        .unwrap();
    let confirmed = confirm_checkout(
        pool,
        &principal,
        ConfirmCheckout {
            quote_id: quote.quote_id,
            quote_version: quote.version,
            action_ref,
            method,
        },
        15,
    )
    .await
    .unwrap();

    let (attempt_id, job_id, merchant_ref, reservation_deadline): (
        Uuid,
        Uuid,
        String,
        DateTime<Utc>,
    ) = sqlx::query_as(
        "SELECT p.id, j.id, i.merchant_ref, min(r.original_deadline)
         FROM payment_intents i
         JOIN payment_attempts p ON p.intent_id = i.id
         JOIN outbox_jobs j ON j.business_key = i.id::text AND j.kind = 'create_payment'
         JOIN inventory_reservations r ON r.order_id = i.order_id
         WHERE i.id = $1
         GROUP BY p.id, j.id, i.merchant_ref",
    )
    .bind(confirmed.payment_intent_id)
    .fetch_one(pool)
    .await
    .unwrap();

    CommittedCheckout {
        order_id: confirmed.order_id,
        intent_id: confirmed.payment_intent_id,
        attempt_id,
        job_id,
        merchant_ref,
        idempotency_key: confirmed.idempotency_key,
        reservation_deadline,
    }
}

fn db_url(pool: &PgPool) -> String {
    pool.connect_options().to_url_lossy().to_string()
}

fn mcp_server_bin() -> PathBuf {
    let mut path = std::env::current_exe().expect("current test executable");
    path.pop();
    if path.ends_with("deps") {
        path.pop();
    }
    path.push(format!("mcp-server{}", std::env::consts::EXE_SUFFIX));
    assert!(
        path.exists(),
        "mcp-server binary not found at {}; build mcp-server before running worker recovery tests",
        path.display()
    );
    path
}

async fn provider_count(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM mock_provider_payments")
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn intent_count(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM payment_intents")
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn attempt_row(pool: &PgPool, attempt_id: Uuid) -> (String, Option<String>, Option<Value>) {
    sqlx::query_as("SELECT status, provider_ref, artifact FROM payment_attempts WHERE id = $1")
        .bind(attempt_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn job_state(pool: &PgPool, job_id: Uuid) -> (String, i32) {
    sqlx::query_as("SELECT state, attempts FROM outbox_jobs WHERE id = $1")
        .bind(job_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Counting wrapper around the real stdio MCP gateway.
struct CountingGateway<G> {
    inner: G,
    create_calls: AtomicUsize,
    inquire_calls: AtomicUsize,
}

impl<G> CountingGateway<G> {
    fn new(inner: G) -> Self {
        Self {
            inner,
            create_calls: AtomicUsize::new(0),
            inquire_calls: AtomicUsize::new(0),
        }
    }

    fn creates(&self) -> usize {
        self.create_calls.load(Ordering::SeqCst)
    }

    fn inquiries(&self) -> usize {
        self.inquire_calls.load(Ordering::SeqCst)
    }
}

impl<G: PaymentGateway + Sync> PaymentGateway for CountingGateway<G> {
    async fn create(
        &self,
        claim: PaymentJobClaim,
        binding: &CommittedPaymentJob,
    ) -> Result<ProviderPayment, GatewayError> {
        self.create_calls.fetch_add(1, Ordering::SeqCst);
        self.inner.create(claim, binding).await
    }

    async fn inquire(
        &self,
        merchant_ref: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<ProviderPayment>, GatewayError> {
        self.inquire_calls.fetch_add(1, Ordering::SeqCst);
        self.inner.inquire(merchant_ref, now).await
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn processes_committed_link_and_qr_jobs_over_real_mcp_stdio(pool: PgPool) {
    seed(&pool).await;
    let link_checkout = commit_checkout(&pool, PaymentMethod::Link).await;
    let qr_checkout = commit_checkout(&pool, PaymentMethod::PromptpayQr).await;

    let gateway = CountingGateway::new(
        McpPaymentGateway::new(pool.clone(), mcp_server_bin(), db_url(&pool), ORIGIN).unwrap(),
    );
    let config = CreatePaymentConfig::new(ORIGIN);

    let first = process_next_create_payment_job(&pool, &gateway, &config)
        .await
        .unwrap();
    let CreatePaymentOutcome::Recorded {
        attempt_id,
        provider_ref,
        status,
        recovered_via_inquiry,
    } = first
    else {
        panic!("expected Recorded for link checkout, got {first:?}");
    };
    assert_eq!(attempt_id, link_checkout.attempt_id);
    assert_eq!(status, "PENDING");
    assert!(!recovered_via_inquiry);

    let (db_status, db_ref, db_artifact) = attempt_row(&pool, link_checkout.attempt_id).await;
    assert_eq!(db_status, "PENDING");
    assert_eq!(db_ref.as_deref(), Some(provider_ref.to_string().as_str()));
    let artifact = db_artifact.expect("link artifact");
    assert!(
        artifact["checkout_url"]
            .as_str()
            .unwrap()
            .starts_with(ORIGIN)
    );
    assert!(artifact.get("qr_ref").is_none());
    assert_eq!(job_state(&pool, link_checkout.job_id).await.0, "COMPLETED");

    let second = process_next_create_payment_job(&pool, &gateway, &config)
        .await
        .unwrap();
    let CreatePaymentOutcome::Recorded {
        attempt_id,
        provider_ref,
        status,
        recovered_via_inquiry,
    } = second
    else {
        panic!("expected Recorded for qr checkout, got {second:?}");
    };
    assert_eq!(attempt_id, qr_checkout.attempt_id);
    assert_eq!(status, "PENDING");
    assert!(!recovered_via_inquiry);

    let (db_status, db_ref, db_artifact) = attempt_row(&pool, qr_checkout.attempt_id).await;
    assert_eq!(db_status, "PENDING");
    assert_eq!(db_ref.as_deref(), Some(provider_ref.to_string().as_str()));
    let artifact = db_artifact.expect("qr artifact");
    assert_eq!(
        artifact["qr_ref"].as_str(),
        Some(format!("TEST-PROMPTPAY-{provider_ref}").as_str())
    );
    assert!(artifact.get("checkout_url").is_none());
    assert_eq!(job_state(&pool, qr_checkout.job_id).await.0, "COMPLETED");

    assert_eq!(
        process_next_create_payment_job(&pool, &gateway, &config)
            .await
            .unwrap(),
        CreatePaymentOutcome::NoJob
    );
    assert_eq!(gateway.creates(), 2);
    assert_eq!(gateway.inquiries(), 0);
    assert_eq!(provider_count(&pool).await, 2);
}

#[sqlx::test(migrations = "../../migrations")]
async fn worker_crash_after_commit_and_claim_before_provider_creates_once(pool: PgPool) {
    seed(&pool).await;
    let checkout = commit_checkout(&pool, PaymentMethod::Link).await;

    // Worker 1 claims the committed job and crashes before calling the provider.
    let claimed = claim_outbox_job_of_kind::<CreatePaymentPayload>(
        &pool,
        JobKind::CreatePayment,
        Duration::seconds(30),
        5,
    )
    .await
    .unwrap()
    .expect("first worker claims job");
    assert_eq!(claimed.id, checkout.job_id);
    assert_eq!(claimed.attempts, 1);
    assert_eq!(provider_count(&pool).await, 0);

    // Lease expires and maintenance recovers the job for Worker 2.
    sqlx::query(
        "UPDATE outbox_jobs SET lease_until = statement_timestamp() - interval '1 second' WHERE id = $1",
    )
    .bind(checkout.job_id)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        recover_expired_leases(&pool, "outbox_jobs").await.unwrap(),
        1
    );

    // Worker 2 starts fresh: inquiries first (proves provider has no record), then creates once.
    let gateway = CountingGateway::new(
        McpPaymentGateway::new(pool.clone(), mcp_server_bin(), db_url(&pool), ORIGIN).unwrap(),
    );
    let config = CreatePaymentConfig::new(ORIGIN);

    let outcome = process_next_create_payment_job(&pool, &gateway, &config)
        .await
        .unwrap();
    assert!(matches!(
        outcome,
        CreatePaymentOutcome::Recorded {
            recovered_via_inquiry: false,
            ..
        }
    ));
    assert_eq!(gateway.inquiries(), 1);
    assert_eq!(gateway.creates(), 1);
    assert_eq!(provider_count(&pool).await, 1);
    assert_eq!(intent_count(&pool).await, 1);
    assert_eq!(attempt_row(&pool, checkout.attempt_id).await.0, "PENDING");
    assert_eq!(
        job_state(&pool, checkout.job_id).await,
        ("COMPLETED".into(), 2)
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn worker_crash_after_provider_accepts_recovers_via_inquiry_without_duplicate_create(
    pool: PgPool,
) {
    seed(&pool).await;
    let checkout = commit_checkout(&pool, PaymentMethod::Link).await;

    // Worker 1 claims the job, provider accepts the payment, and Worker 1 crashes before saving.
    let claimed = claim_outbox_job_of_kind::<CreatePaymentPayload>(
        &pool,
        JobKind::CreatePayment,
        Duration::seconds(30),
        5,
    )
    .await
    .unwrap()
    .expect("worker 1 claims job");
    assert_eq!(claimed.attempts, 1);

    let provider = MockPaymentProvider::new(pool.clone(), ORIGIN).unwrap();
    let accepted = provider
        .create(
            &CreateMockPayment {
                merchant_ref: &checkout.merchant_ref,
                idempotency_key: checkout.idempotency_key,
                order_id: checkout.order_id,
                amount_minor: 21_500,
                currency: "THB",
                method: PaymentMethod::Link,
                expires_at: checkout.reservation_deadline,
            },
            Utc::now(),
        )
        .await
        .unwrap();
    assert_eq!(provider_count(&pool).await, 1);
    assert_eq!(attempt_row(&pool, checkout.attempt_id).await.0, "CREATED");

    // Lease expires and Worker 2 restarts.
    sqlx::query(
        "UPDATE outbox_jobs SET lease_until = statement_timestamp() - interval '1 second' WHERE id = $1",
    )
    .bind(checkout.job_id)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        recover_expired_leases(&pool, "outbox_jobs").await.unwrap(),
        1
    );

    let gateway = CountingGateway::new(
        McpPaymentGateway::new(pool.clone(), mcp_server_bin(), db_url(&pool), ORIGIN).unwrap(),
    );
    let config = CreatePaymentConfig::new(ORIGIN);

    let outcome = process_next_create_payment_job(&pool, &gateway, &config)
        .await
        .unwrap();
    assert_eq!(
        outcome,
        CreatePaymentOutcome::Recorded {
            attempt_id: checkout.attempt_id,
            provider_ref: accepted.provider_ref,
            status: "PENDING".into(),
            recovered_via_inquiry: true,
        }
    );
    // Worker 2 MUST NOT send a second create call.
    assert_eq!(gateway.inquiries(), 1);
    assert_eq!(gateway.creates(), 0);
    assert_eq!(provider_count(&pool).await, 1);
    assert_eq!(intent_count(&pool).await, 1);

    let (status, provider_ref, artifact) = attempt_row(&pool, checkout.attempt_id).await;
    assert_eq!(status, "PENDING");
    assert_eq!(
        provider_ref.as_deref(),
        Some(accepted.provider_ref.to_string().as_str())
    );
    assert!(artifact.is_some());
    assert_eq!(job_state(&pool, checkout.job_id).await.0, "COMPLETED");
}

struct AcceptThenTimeoutGateway {
    provider: MockPaymentProvider,
    create_calls: AtomicUsize,
    inquire_calls: AtomicUsize,
}

impl PaymentGateway for AcceptThenTimeoutGateway {
    async fn create(
        &self,
        _claim: PaymentJobClaim,
        binding: &CommittedPaymentJob,
    ) -> Result<ProviderPayment, GatewayError> {
        self.create_calls.fetch_add(1, Ordering::SeqCst);
        let req = CreateMockPayment {
            merchant_ref: &binding.merchant_ref,
            idempotency_key: binding.idempotency_key,
            order_id: binding.order_id,
            amount_minor: binding.amount_minor,
            currency: &binding.currency,
            method: binding.method,
            expires_at: binding.reservation_deadline.unwrap(),
        };
        let _ = self
            .provider
            .accept_then_timeout(&req, binding.checked_at)
            .await;
        Err(GatewayError::Timeout)
    }

    async fn inquire(
        &self,
        merchant_ref: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<ProviderPayment>, GatewayError> {
        self.inquire_calls.fetch_add(1, Ordering::SeqCst);
        let found = self
            .provider
            .inquire(merchant_ref, now)
            .await
            .map_err(|err| GatewayError::Unavailable(err.to_string()))?;
        Ok(found.map(ProviderPayment::from))
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn timeout_after_provider_accepts_marks_unknown_then_recovers_via_inquiry(pool: PgPool) {
    seed(&pool).await;
    let checkout = commit_checkout(&pool, PaymentMethod::PromptpayQr).await;

    let gateway = AcceptThenTimeoutGateway {
        provider: MockPaymentProvider::new(pool.clone(), ORIGIN).unwrap(),
        create_calls: AtomicUsize::new(0),
        inquire_calls: AtomicUsize::new(0),
    };
    let mut config = CreatePaymentConfig::new(ORIGIN);
    config.retry_delay = Duration::seconds(0);

    // Attempt 1: provider accepts then response times out -> UNKNOWN.
    let first = process_next_create_payment_job(&pool, &gateway, &config)
        .await
        .unwrap();
    assert_eq!(
        first,
        CreatePaymentOutcome::Unknown {
            attempt_id: checkout.attempt_id,
            retry_scheduled: true,
        }
    );
    assert_eq!(gateway.create_calls.load(Ordering::SeqCst), 1);
    assert_eq!(provider_count(&pool).await, 1);
    assert_eq!(
        attempt_row(&pool, checkout.attempt_id).await,
        ("UNKNOWN".into(), None, None)
    );
    assert_eq!(
        job_state(&pool, checkout.job_id).await,
        ("PENDING".into(), 1)
    );

    // Attempt 2: recovers UNKNOWN via inquiry using the same merchant_ref / intent without creating again.
    let second = process_next_create_payment_job(&pool, &gateway, &config)
        .await
        .unwrap();
    assert!(matches!(
        second,
        CreatePaymentOutcome::Recorded {
            attempt_id,
            recovered_via_inquiry: true,
            ..
        } if attempt_id == checkout.attempt_id
    ));
    assert_eq!(gateway.create_calls.load(Ordering::SeqCst), 1);
    assert_eq!(gateway.inquire_calls.load(Ordering::SeqCst), 1);
    assert_eq!(provider_count(&pool).await, 1);
    assert_eq!(intent_count(&pool).await, 1);

    let (status, provider_ref, artifact) = attempt_row(&pool, checkout.attempt_id).await;
    assert_eq!(status, "PENDING");
    assert!(provider_ref.is_some());
    assert!(
        artifact.unwrap()["qr_ref"]
            .as_str()
            .unwrap()
            .starts_with("TEST-PROMPTPAY-")
    );
    assert_eq!(job_state(&pool, checkout.job_id).await.0, "COMPLETED");
}

struct FailingInquiryGateway {
    create_calls: AtomicUsize,
    inquire_calls: AtomicUsize,
}

impl PaymentGateway for FailingInquiryGateway {
    async fn create(
        &self,
        _claim: PaymentJobClaim,
        _binding: &CommittedPaymentJob,
    ) -> Result<ProviderPayment, GatewayError> {
        self.create_calls.fetch_add(1, Ordering::SeqCst);
        Err(GatewayError::Timeout)
    }

    async fn inquire(
        &self,
        _merchant_ref: &str,
        _now: DateTime<Utc>,
    ) -> Result<Option<ProviderPayment>, GatewayError> {
        self.inquire_calls.fetch_add(1, Ordering::SeqCst);
        Err(GatewayError::Unavailable(
            "provider inquiry unreachable".into(),
        ))
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn unprovable_unknown_stops_resending_create_when_inquiry_fails(pool: PgPool) {
    seed(&pool).await;
    let checkout = commit_checkout(&pool, PaymentMethod::Link).await;

    let gateway = FailingInquiryGateway {
        create_calls: AtomicUsize::new(0),
        inquire_calls: AtomicUsize::new(0),
    };
    let mut config = CreatePaymentConfig::new(ORIGIN);
    config.retry_delay = Duration::seconds(0);
    config.max_attempts = 2;

    // Attempt 1: create times out -> UNKNOWN, retry scheduled.
    let first = process_next_create_payment_job(&pool, &gateway, &config)
        .await
        .unwrap();
    assert_eq!(
        first,
        CreatePaymentOutcome::Unknown {
            attempt_id: checkout.attempt_id,
            retry_scheduled: true,
        }
    );
    assert_eq!(gateway.create_calls.load(Ordering::SeqCst), 1);

    // Attempt 2: inquiry fails -> cannot prove provider state, MUST NOT resend create.
    let second = process_next_create_payment_job(&pool, &gateway, &config)
        .await
        .unwrap();
    assert_eq!(
        second,
        CreatePaymentOutcome::Unknown {
            attempt_id: checkout.attempt_id,
            retry_scheduled: false,
        }
    );
    assert_eq!(gateway.create_calls.load(Ordering::SeqCst), 1);
    assert_eq!(gateway.inquire_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        attempt_row(&pool, checkout.attempt_id).await,
        ("UNKNOWN".into(), None, None)
    );
    assert_eq!(
        job_state(&pool, checkout.job_id).await,
        ("FAILED".into(), 2)
    );
    assert_eq!(intent_count(&pool).await, 1);

    // No further attempts are dispatched.
    assert_eq!(
        process_next_create_payment_job(&pool, &gateway, &config)
            .await
            .unwrap(),
        CreatePaymentOutcome::NoJob
    );
    assert_eq!(gateway.create_calls.load(Ordering::SeqCst), 1);
}

struct TamperedGateway {
    tamper: fn(&CommittedPaymentJob) -> ProviderPayment,
}

impl PaymentGateway for TamperedGateway {
    async fn create(
        &self,
        _claim: PaymentJobClaim,
        binding: &CommittedPaymentJob,
    ) -> Result<ProviderPayment, GatewayError> {
        Ok((self.tamper)(binding))
    }

    async fn inquire(
        &self,
        _merchant_ref: &str,
        _now: DateTime<Utc>,
    ) -> Result<Option<ProviderPayment>, GatewayError> {
        Ok(None)
    }
}

fn valid_link_payment(binding: &CommittedPaymentJob) -> ProviderPayment {
    let provider_ref = Uuid::new_v4();
    ProviderPayment {
        provider_ref,
        merchant_ref: binding.merchant_ref.clone(),
        order_id: binding.order_id,
        amount_minor: binding.amount_minor,
        currency: binding.currency.clone(),
        method: PaymentMethod::Link,
        status: MockPaymentStatus::Pending,
        artifact: Some(MockArtifact::Link {
            checkout_url: format!(
                "{ORIGIN}/mock/checkout?order_id={}&checkout_ref={provider_ref}",
                binding.order_id
            ),
        }),
        expires_at: binding.reservation_deadline.unwrap(),
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn rejects_mismatched_amount_reference_artifact_origin_or_expiry_before_saving(pool: PgPool) {
    seed(&pool).await;
    let config = CreatePaymentConfig::new(ORIGIN);

    type TamperFn = fn(&CommittedPaymentJob) -> ProviderPayment;
    let cases: &[(ValidationFailure, TamperFn)] = &[
        (ValidationFailure::AmountMismatch, |b| {
            let mut p = valid_link_payment(b);
            p.amount_minor += 1;
            p
        }),
        (ValidationFailure::MerchantRefMismatch, |b| {
            let mut p = valid_link_payment(b);
            p.merchant_ref = "wrong-merchant-ref".into();
            p
        }),
        (ValidationFailure::ArtifactMismatch, |b| {
            let mut p = valid_link_payment(b);
            p.artifact = Some(MockArtifact::PromptpayQr {
                qr_ref: format!("TEST-PROMPTPAY-{}", p.provider_ref),
            });
            p
        }),
        (ValidationFailure::UntrustedCheckoutUrl, |b| {
            let mut p = valid_link_payment(b);
            p.artifact = Some(MockArtifact::Link {
                checkout_url: format!(
                    "https://evil.example.invalid/mock/checkout?order_id={}&checkout_ref={}",
                    b.order_id, p.provider_ref
                ),
            });
            p
        }),
        (ValidationFailure::ExpiryExceedsReservation, |b| {
            let mut p = valid_link_payment(b);
            p.expires_at = b.reservation_deadline.unwrap() + Duration::minutes(5);
            p
        }),
    ];

    for (expected_failure, tamper) in cases {
        let checkout = commit_checkout(&pool, PaymentMethod::Link).await;
        // Reset stock so subsequent iterations can also reserve 2 items.
        sqlx::query("UPDATE inventory SET available = 5, reserved = 0, sold = 0")
            .execute(&pool)
            .await
            .unwrap();

        let gateway = TamperedGateway { tamper: *tamper };
        let outcome = process_next_create_payment_job(&pool, &gateway, &config)
            .await
            .unwrap();
        assert_eq!(
            outcome,
            CreatePaymentOutcome::ValidationRejected {
                attempt_id: checkout.attempt_id,
                reason: *expected_failure,
            }
        );

        let (status, provider_ref, artifact) = attempt_row(&pool, checkout.attempt_id).await;
        assert_eq!(status, "UNKNOWN");
        assert!(provider_ref.is_none());
        assert!(artifact.is_none());
        assert_eq!(job_state(&pool, checkout.job_id).await.0, "FAILED");
        let _ = checkout.intent_id;
    }
}
