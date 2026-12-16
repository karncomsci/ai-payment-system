//! Payment reconciliation, single 15-minute `UNKNOWN` hold extension, `REVIEW_REQUIRED`
//! escalation, and exactly-once inventory release (T024, E20–E22).
//!
//! Safety invariants:
//! - Never holds database locks while calling provider inquiry.
//! - At `original_deadline`, if payment status is `UNKNOWN`, extends `hold_until` ONCE to
//!   `original_deadline + 15 minutes` (never shifted by worker start time) and NEVER extends
//!   `payment_attempts.expiry` or exposes a stale artifact.
//! - At or after `original_deadline + 15 minutes` (including after a worker restart past the
//!   deadline), escalates to `REVIEW_REQUIRED` and keeps `inventory_reservations` in `HELD`.
//! - Valid payment proof (`paid_at <= expiry`) settles atomically via `application::settlement`.
//! - Releases `HELD -> RELEASED` (`reserved -> available`) AT MOST ONCE and only when
//!   confirmed non-payable with no settlement and no active payment attempt.

use std::future::Future;

use application::settlement::{
    EvidenceSource, MOCK_MODE, MOCK_PROVIDER, PaymentEvidence, ProviderOutcome, SettlementError,
    SettlementOutcome, apply_payment_evidence,
};
use chrono::{DateTime, Duration, Utc};
use infrastructure::jobs::{JobError, JobKind, claim_outbox_job_of_kind};
use infrastructure::mock_payment::{
    MockPayment, MockPaymentError, MockPaymentProvider, MockPaymentStatus,
};
use serde::Deserialize;
use serde_json::json;
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

pub const UNKNOWN_EXTENSION_MINUTES: i64 = 15;

/// Provider inquiry abstraction so production uses `MockPaymentProvider` and tests
/// can inject timeouts or controlled clock outcomes.
pub trait InquiryClient {
    fn inquire(
        &self,
        merchant_ref: &str,
        now: DateTime<Utc>,
    ) -> impl Future<Output = Result<Option<MockPayment>, MockPaymentError>> + Send;
}

impl InquiryClient for MockPaymentProvider {
    async fn inquire(
        &self,
        merchant_ref: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<MockPayment>, MockPaymentError> {
        MockPaymentProvider::inquire(self, merchant_ref, now).await
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReconcileOutcome {
    NoAction,
    NotDue,
    StillPending,
    UnknownWaiting,
    ExtendedOnce { hold_until: DateTime<Utc> },
    EscalatedToReview,
    Settled,
    Released,
}

#[derive(Debug, thiserror::Error)]
pub enum ReconcileError {
    #[error(transparent)]
    Settlement(#[from] SettlementError),
    #[error("reconciliation database operation failed: {0}")]
    Database(#[from] sqlx::Error),
    #[error(transparent)]
    Job(#[from] JobError),
}

#[derive(Deserialize)]
struct RequestedOrder {
    order_id: Uuid,
}

pub async fn reconcile_admin_request<I: InquiryClient>(
    pool: &PgPool,
    inquiry: &I,
) -> Result<(), ReconcileError> {
    let Some(job) = claim_outbox_job_of_kind::<RequestedOrder>(
        pool,
        JobKind::AdminReconcilePayment,
        Duration::minutes(2),
        5,
    )
    .await?
    else {
        return Ok(());
    };
    let result = reconcile_order(pool, inquiry, job.payload.order_id, Utc::now()).await;
    let next_state = match (&result, job.attempts) {
        (Ok(_), _) => "COMPLETED",
        (Err(_), 5..) => "FAILED",
        (Err(_), _) => "PENDING",
    };
    sqlx::query(
        "UPDATE outbox_jobs SET state = $3, lease_until = NULL,
             next_run_at = CASE WHEN $3 = 'PENDING' THEN statement_timestamp() + interval '15 seconds' END,
             updated_at = statement_timestamp()
         WHERE id = $1 AND attempts = $2 AND state = 'PROCESSING'",
    )
    .bind(job.id)
    .bind(job.attempts)
    .bind(next_state)
    .execute(pool)
    .await?;
    result.map(|_| ())
}

#[derive(FromRow)]
struct OrderSnapshot {
    order_status: String,
    merchant_ref: String,
    attempt_id: Uuid,
    attempt_status: String,
    original_deadline: DateTime<Utc>,
    hold_until: DateTime<Utc>,
}

/// Find due orders with `HELD` reservations (at/past `hold_until` or `UNKNOWN` attempt)
/// and reconcile each using the provided controlled clock `now`.
pub async fn reconcile_due_orders<I: InquiryClient>(
    pool: &PgPool,
    inquiry: &I,
    now: DateTime<Utc>,
    limit: i64,
) -> Result<Vec<(Uuid, ReconcileOutcome)>, ReconcileError> {
    let order_ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT r.order_id
         FROM inventory_reservations r
         JOIN orders o ON o.id = r.order_id
         LEFT JOIN payment_attempts p
           ON p.order_id = o.id
          AND p.status IN ('CREATED', 'PENDING', 'UNKNOWN', 'REVIEW_REQUIRED')
         WHERE r.state = 'HELD'
           AND o.status IN ('PENDING_PAYMENT', 'REVIEW_REQUIRED')
           AND NOT EXISTS (SELECT 1 FROM payment_intents i
                           WHERE i.order_id = o.id AND i.generation = o.generation AND i.mode = 'stripe_test')
           AND (r.hold_until <= $1 OR p.status IN ('PENDING', 'UNKNOWN') OR p.id IS NULL)
         LIMIT $2",
    )
    .bind(now)
    .bind(limit.max(1))
    .fetch_all(pool)
    .await?;

    let mut results = Vec::with_capacity(order_ids.len());
    for order_id in order_ids {
        let outcome = reconcile_order(pool, inquiry, order_id, now).await?;
        results.push((order_id, outcome));
    }
    Ok(results)
}

/// Reconcile a single order at controlled clock time `now`.
pub async fn reconcile_order<I: InquiryClient>(
    pool: &PgPool,
    inquiry: &I,
    order_id: Uuid,
    now: DateTime<Utc>,
) -> Result<ReconcileOutcome, ReconcileError> {
    let Some(snapshot) = load_order_snapshot(pool, order_id).await? else {
        return Ok(ReconcileOutcome::NoAction);
    };

    if matches!(snapshot.order_status.as_str(), "PAID" | "CANCELLED") {
        return Ok(ReconcileOutcome::NoAction);
    }

    // If the latest attempt is already non-payable terminal (FAILED/EXPIRED, or CANCELLED
    // past hold_until), release held stock once without needing another inquiry.
    if matches!(snapshot.attempt_status.as_str(), "FAILED" | "EXPIRED")
        || (snapshot.attempt_status == "CANCELLED" && now >= snapshot.hold_until)
    {
        return release_if_non_payable(pool, order_id, now).await;
    }

    if now < snapshot.original_deadline
        && !matches!(
            snapshot.attempt_status.as_str(),
            "PENDING" | "UNKNOWN" | "REVIEW_REQUIRED"
        )
    {
        return Ok(ReconcileOutcome::NotDue);
    }

    // Perform inquiry OUTSIDE any database transaction.
    match inquiry.inquire(&snapshot.merchant_ref, now).await {
        Ok(Some(payment)) => match payment.status {
            MockPaymentStatus::Succeeded => {
                let evidence = PaymentEvidence {
                    source: EvidenceSource::Inquiry,
                    event_key: format!("reconcile:{order_id}:succeeded:{}", payment.provider_ref),
                    provider: MOCK_PROVIDER.to_owned(),
                    mode: MOCK_MODE.to_owned(),
                    merchant_ref: payment.merchant_ref,
                    provider_ref: payment.provider_ref.to_string(),
                    order_id: payment.order_id,
                    amount_minor: payment.amount_minor,
                    currency: payment.currency.to_owned(),
                    outcome: ProviderOutcome::Succeeded,
                    paid_at: payment.paid_at,
                    observed_at: now,
                };
                match apply_payment_evidence(pool, &evidence).await? {
                    SettlementOutcome::Settled { .. }
                    | SettlementOutcome::AlreadyPaid
                    | SettlementOutcome::DuplicateEvent => Ok(ReconcileOutcome::Settled),
                    SettlementOutcome::ReviewRequired { .. } => {
                        Ok(ReconcileOutcome::EscalatedToReview)
                    }
                    _ => handle_unknown_at_clock(pool, order_id, snapshot.attempt_id, now).await,
                }
            }
            MockPaymentStatus::Failed
            | MockPaymentStatus::Expired
            | MockPaymentStatus::Cancelled => {
                let (outcome, label) = match payment.status {
                    MockPaymentStatus::Failed => (ProviderOutcome::Failed, "failed"),
                    MockPaymentStatus::Expired => (ProviderOutcome::Expired, "expired"),
                    MockPaymentStatus::Cancelled => (ProviderOutcome::Cancelled, "cancelled"),
                    _ => unreachable!(),
                };
                let evidence = PaymentEvidence {
                    source: EvidenceSource::Inquiry,
                    event_key: format!("reconcile:{order_id}:{label}:{}", payment.provider_ref),
                    provider: MOCK_PROVIDER.to_owned(),
                    mode: MOCK_MODE.to_owned(),
                    merchant_ref: payment.merchant_ref,
                    provider_ref: payment.provider_ref.to_string(),
                    order_id: payment.order_id,
                    amount_minor: payment.amount_minor,
                    currency: payment.currency.to_owned(),
                    outcome,
                    paid_at: None,
                    observed_at: now,
                };
                let _ = apply_payment_evidence(pool, &evidence).await?;

                // Do not auto-release on CANCELLED before hold_until (method change uses
                // CANCELLED while keeping the reservation for the new method).
                if payment.status == MockPaymentStatus::Cancelled && now < snapshot.hold_until {
                    return Ok(ReconcileOutcome::StillPending);
                }
                release_if_non_payable(pool, order_id, now).await
            }
            MockPaymentStatus::Pending => {
                if now < snapshot.original_deadline {
                    Ok(ReconcileOutcome::StillPending)
                } else {
                    // Provider still reports PENDING at/past our reservation deadline:
                    // treat as UNKNOWN so we never release stock while still payable.
                    handle_unknown_at_clock(pool, order_id, snapshot.attempt_id, now).await
                }
            }
        },
        Ok(None) => {
            // Provider definitively has no payment for this merchant_ref.
            if now >= snapshot.original_deadline {
                mark_attempt_expired_and_release(pool, order_id, snapshot.attempt_id, now).await
            } else {
                Ok(ReconcileOutcome::StillPending)
            }
        }
        Err(_) if now < snapshot.original_deadline && snapshot.attempt_status == "PENDING" => {
            Ok(ReconcileOutcome::StillPending)
        }
        Err(_) => {
            // Inquiry failed / timed out: payment status is UNKNOWN.
            handle_unknown_at_clock(pool, order_id, snapshot.attempt_id, now).await
        }
    }
}

pub(crate) async fn handle_unknown_at_clock(
    pool: &PgPool,
    order_id: Uuid,
    attempt_id: Uuid,
    now: DateTime<Utc>,
) -> Result<ReconcileOutcome, ReconcileError> {
    let mut tx = pool.begin().await?;

    let order_status: String =
        sqlx::query_scalar("SELECT status FROM orders WHERE id = $1 FOR UPDATE")
            .bind(order_id)
            .fetch_one(&mut *tx)
            .await?;
    if order_status == "PAID" || order_status == "CANCELLED" {
        tx.commit().await?;
        return Ok(ReconcileOutcome::NoAction);
    }

    sqlx::query(
        "UPDATE payment_attempts
         SET status = 'UNKNOWN',
             artifact = NULL,
             updated_at = statement_timestamp()
         WHERE id = $1 AND status IN ('CREATED', 'PENDING')",
    )
    .bind(attempt_id)
    .execute(&mut *tx)
    .await?;

    let deadlines: Vec<DateTime<Utc>> = sqlx::query_scalar(
        "SELECT original_deadline
         FROM inventory_reservations
         WHERE order_id = $1 AND state = 'HELD'
         ORDER BY variant_id
         FOR UPDATE",
    )
    .bind(order_id)
    .fetch_all(&mut *tx)
    .await?;

    let Some(original_deadline) = deadlines.into_iter().min() else {
        tx.commit().await?;
        return Ok(ReconcileOutcome::NoAction);
    };
    let extension_limit = original_deadline + Duration::minutes(UNKNOWN_EXTENSION_MINUTES);

    if now < original_deadline {
        tx.commit().await?;
        return Ok(ReconcileOutcome::UnknownWaiting);
    }

    if now < extension_limit {
        // Extend hold_until ONCE strictly from original_deadline + 15 minutes.
        // Never modify payment_attempts.expiry or restore an artifact.
        let updated = sqlx::query(
            "UPDATE inventory_reservations
             SET hold_until = original_deadline + interval '15 minutes',
                 extended_at = $1,
                 updated_at = statement_timestamp()
             WHERE order_id = $2
               AND state = 'HELD'
               AND extended_at IS NULL",
        )
        .bind(now)
        .bind(order_id)
        .execute(&mut *tx)
        .await?
        .rows_affected();

        tx.commit().await?;
        if updated > 0 {
            return Ok(ReconcileOutcome::ExtendedOnce {
                hold_until: extension_limit,
            });
        }
        return Ok(ReconcileOutcome::UnknownWaiting);
    }

    // At or past original_deadline + 15 minutes (including after worker restart past deadline):
    // escalate to REVIEW_REQUIRED and keep stock HELD until resolved.
    let reviewed_order = sqlx::query(
        "UPDATE orders
         SET status = 'REVIEW_REQUIRED',
             updated_at = statement_timestamp()
         WHERE id = $1 AND status = 'PENDING_PAYMENT'",
    )
    .bind(order_id)
    .execute(&mut *tx)
    .await?
    .rows_affected();

    let reviewed_attempt = sqlx::query(
        "UPDATE payment_attempts
         SET status = 'REVIEW_REQUIRED',
             artifact = NULL,
             updated_at = statement_timestamp()
         WHERE id = $1 AND status IN ('CREATED', 'PENDING', 'UNKNOWN')",
    )
    .bind(attempt_id)
    .execute(&mut *tx)
    .await?
    .rows_affected();

    if reviewed_order == 0 && reviewed_attempt == 0 {
        tx.commit().await?;
        return Ok(ReconcileOutcome::NoAction);
    }

    sqlx::query(
        "INSERT INTO audit_logs
            (correlation_id, actor_type, actor_id, action, resource_type, resource_id, details)
         VALUES ($1, 'WORKER', 'reconcile', 'PAYMENT_UNKNOWN_REVIEW_REQUIRED', 'order', $2, $3)",
    )
    .bind(Uuid::new_v4())
    .bind(order_id.to_string())
    .bind(json!({
        "attempt_id": attempt_id,
        "original_deadline": original_deadline,
        "extension_limit": extension_limit,
        "observed_at": now,
    }))
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(ReconcileOutcome::EscalatedToReview)
}

async fn mark_attempt_expired_and_release(
    pool: &PgPool,
    order_id: Uuid,
    attempt_id: Uuid,
    now: DateTime<Utc>,
) -> Result<ReconcileOutcome, ReconcileError> {
    sqlx::query(
        "UPDATE payment_attempts
         SET status = 'EXPIRED',
             artifact = NULL,
             verified_at = GREATEST($1, created_at),
             updated_at = statement_timestamp()
         WHERE id = $2 AND status IN ('CREATED', 'PENDING', 'UNKNOWN', 'REVIEW_REQUIRED')",
    )
    .bind(now)
    .bind(attempt_id)
    .execute(pool)
    .await?;

    release_if_non_payable(pool, order_id, now).await
}

/// Release `HELD` reservations (`reserved -> available`) AT MOST ONCE when confirmed that
/// no settlement exists and no payment attempt remains active/payable.
pub(crate) async fn release_if_non_payable(
    pool: &PgPool,
    order_id: Uuid,
    now: DateTime<Utc>,
) -> Result<ReconcileOutcome, ReconcileError> {
    let mut tx = pool.begin().await?;

    let order_status: String =
        sqlx::query_scalar("SELECT status FROM orders WHERE id = $1 FOR UPDATE")
            .bind(order_id)
            .fetch_one(&mut *tx)
            .await?;

    if order_status == "PAID" || order_status == "CANCELLED" {
        tx.commit().await?;
        return Ok(ReconcileOutcome::NoAction);
    }

    let has_settlement: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM settlements WHERE order_id = $1)")
            .bind(order_id)
            .fetch_one(&mut *tx)
            .await?;
    if has_settlement {
        tx.commit().await?;
        return Ok(ReconcileOutcome::NoAction);
    }

    let change_holds_stock = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (
             SELECT 1 FROM orders o
             JOIN method_change_requests m ON m.order_id = o.id AND m.generation = o.generation
             JOIN inventory_reservations r ON r.order_id = o.id
             WHERE o.id = $1 AND m.state IN ('CANCELLING', 'AWAITING_CONFIRMATION')
               AND r.state = 'HELD' AND r.hold_until > $2
         )",
    )
    .bind(order_id)
    .bind(now)
    .fetch_one(&mut *tx)
    .await?;
    if change_holds_stock {
        tx.commit().await?;
        return Ok(ReconcileOutcome::NoAction);
    }

    let has_active_or_succeeded_attempt: bool = sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1 FROM payment_attempts
             WHERE order_id = $1
               AND status IN ('CREATED', 'PENDING', 'UNKNOWN', 'REVIEW_REQUIRED', 'SUCCEEDED')
         )",
    )
    .bind(order_id)
    .fetch_one(&mut *tx)
    .await?;
    if has_active_or_succeeded_attempt {
        tx.commit().await?;
        return Ok(ReconcileOutcome::NoAction);
    }

    // Lock reservations and inventory in variant_id order.
    let held_rows: Vec<(Uuid, i32)> = sqlx::query_as(
        "SELECT variant_id, qty
         FROM inventory_reservations
         WHERE order_id = $1 AND state = 'HELD'
         ORDER BY variant_id
         FOR UPDATE",
    )
    .bind(order_id)
    .fetch_all(&mut *tx)
    .await?;

    if held_rows.is_empty() {
        tx.commit().await?;
        return Ok(ReconcileOutcome::NoAction);
    }

    sqlx::query(
        "SELECT i.variant_id
         FROM inventory_reservations r
         JOIN inventory i ON i.variant_id = r.variant_id
         WHERE r.order_id = $1 AND r.state = 'HELD'
         ORDER BY i.variant_id
         FOR UPDATE OF i",
    )
    .bind(order_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE inventory i
         SET reserved = i.reserved - r.qty,
             available = i.available + r.qty,
             updated_at = statement_timestamp()
         FROM inventory_reservations r
         WHERE r.order_id = $1
           AND r.state = 'HELD'
           AND i.variant_id = r.variant_id",
    )
    .bind(order_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE inventory_reservations
         SET state = 'RELEASED',
             updated_at = statement_timestamp()
         WHERE order_id = $1 AND state = 'HELD'",
    )
    .bind(order_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE orders
         SET status = 'CANCELLED',
             updated_at = statement_timestamp()
         WHERE id = $1 AND status IN ('PENDING_PAYMENT', 'REVIEW_REQUIRED')",
    )
    .bind(order_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT INTO audit_logs
            (correlation_id, actor_type, actor_id, action, resource_type, resource_id, details)
         VALUES ($1, 'WORKER', 'reconcile', 'RESERVATION_RELEASED_NON_PAYABLE', 'order', $2, $3)",
    )
    .bind(Uuid::new_v4())
    .bind(order_id.to_string())
    .bind(json!({ "released_at": now }))
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(ReconcileOutcome::Released)
}

async fn load_order_snapshot(
    pool: &PgPool,
    order_id: Uuid,
) -> Result<Option<OrderSnapshot>, sqlx::Error> {
    sqlx::query_as(
        "SELECT o.status AS order_status,
                i.merchant_ref,
                p.id AS attempt_id,
                p.status AS attempt_status,
                min(r.original_deadline) AS original_deadline,
                min(r.hold_until) AS hold_until
         FROM orders o
         JOIN payment_intents i
           ON i.order_id = o.id
          AND i.generation = o.generation
         JOIN payment_attempts p
           ON p.intent_id = i.id
          AND p.order_id = o.id
         JOIN inventory_reservations r
           ON r.order_id = o.id
          AND r.state = 'HELD'
         WHERE o.id = $1
         GROUP BY o.status, i.merchant_ref, p.id, p.status",
    )
    .bind(order_id)
    .fetch_optional(pool)
    .await
}
