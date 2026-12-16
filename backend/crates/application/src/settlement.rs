//! Unified payment settlement for provider notifications and inquiry results (T023).
//!
//! Enforces FR-010 and E12–E15:
//! - Only verified provider notifications or inquiry results can drive settlement.
//! - Deduplicates by `(provider, mode, event_key)` and enforces one settlement per order.
//! - Locks `orders -> payment_attempts -> inventory_reservations -> inventory` (ordered by
//!   `variant_id`) in one transaction before moving `reserved -> sold`, `HELD -> CONSUMED`,
//!   `attempt -> SUCCEEDED`, `order -> PAID`, inserting `settlements`, and queueing
//!   `outbox_jobs(kind = 'paid_notification')`.
//! - Never downgrades a `PAID` order or `SUCCEEDED` attempt on stale/out-of-order events.
//! - Routes anomalies (wrong amount/currency/merchant_ref, paid after expiry, second
//!   provider_ref, incomplete reservation) to `REVIEW_REQUIRED` + `audit_logs` while
//!   preserving any existing `PAID` state and without double-deducting or auto-releasing stock.

use chrono::{DateTime, Utc};
use serde_json::json;
use sqlx::{FromRow, PgConnection, PgPool};
use uuid::Uuid;

pub const MOCK_PROVIDER: &str = "mock_provider";
pub const MOCK_MODE: &str = "mock";
pub const STRIPE_PROVIDER: &str = "stripe";
pub const STRIPE_MODE: &str = "stripe_test";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EvidenceSource {
    Notification,
    Inquiry,
}

impl EvidenceSource {
    fn as_str(self) -> &'static str {
        match self {
            Self::Notification => "notification",
            Self::Inquiry => "inquiry",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProviderOutcome {
    Pending,
    Succeeded,
    Failed,
    Expired,
    Cancelled,
}

impl ProviderOutcome {
    fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "PENDING",
            Self::Succeeded => "SUCCEEDED",
            Self::Failed => "FAILED",
            Self::Expired => "EXPIRED",
            Self::Cancelled => "CANCELLED",
        }
    }
}

/// Verified provider-side evidence from either webhook notification or inquiry.
/// Client redirects, uploaded slips, or chat claims MUST NEVER construct this directly.
#[derive(Clone, Debug)]
pub struct PaymentEvidence {
    pub source: EvidenceSource,
    pub event_key: String,
    pub provider: String,
    pub mode: String,
    pub merchant_ref: String,
    pub provider_ref: String,
    pub order_id: Uuid,
    pub amount_minor: i64,
    pub currency: String,
    pub outcome: ProviderOutcome,
    pub paid_at: Option<DateTime<Utc>>,
    pub observed_at: DateTime<Utc>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AnomalyReason {
    MerchantRefMismatch,
    ProviderRefMismatch,
    DuplicateDifferentProviderRef,
    AmountMismatch,
    CurrencyMismatch,
    PaidAfterExpiry,
    PaidAfterVerifiedCancellation,
    ReservationIncomplete,
}

impl AnomalyReason {
    fn as_str(self) -> &'static str {
        match self {
            Self::MerchantRefMismatch => "MERCHANT_REF_MISMATCH",
            Self::ProviderRefMismatch => "PROVIDER_REF_MISMATCH",
            Self::DuplicateDifferentProviderRef => "DUPLICATE_DIFFERENT_PROVIDER_REF",
            Self::AmountMismatch => "AMOUNT_MISMATCH",
            Self::CurrencyMismatch => "CURRENCY_MISMATCH",
            Self::PaidAfterExpiry => "PAID_AFTER_EXPIRY",
            Self::PaidAfterVerifiedCancellation => "PAID_AFTER_VERIFIED_CANCELLATION",
            Self::ReservationIncomplete => "RESERVATION_INCOMPLETE",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SettlementOutcome {
    DuplicateEvent,
    AlreadyPaid,
    Settled {
        order_id: Uuid,
        attempt_id: Uuid,
        settlement_id: Uuid,
    },
    TerminalRecorded {
        order_id: Uuid,
        attempt_id: Uuid,
        status: String,
    },
    IgnoredStale {
        order_id: Uuid,
        order_status: String,
    },
    ReviewRequired {
        order_id: Uuid,
        reason: AnomalyReason,
    },
    Rejected {
        reason: &'static str,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum SettlementError {
    #[error("settlement database operation failed: {0}")]
    Database(#[from] sqlx::Error),
}

#[derive(FromRow)]
struct LockedOrder {
    id: Uuid,
    status: String,
    amount_minor: i64,
    currency: String,
}

#[derive(FromRow)]
struct LockedAttempt {
    attempt_id: Uuid,
    status: String,
    provider_ref: Option<String>,
    expiry: Option<DateTime<Utc>>,
}

#[derive(FromRow)]
struct LockedReservation {
    variant_id: Uuid,
    qty: i32,
    state: String,
    original_deadline: DateTime<Utc>,
}

#[derive(FromRow)]
struct LockedInventoryLine {
    variant_id: Uuid,
    order_qty: i32,
    reserved: i32,
}

/// Apply verified provider evidence (notification or inquiry) in a single atomic transaction.
pub async fn apply_payment_evidence(
    pool: &PgPool,
    evidence: &PaymentEvidence,
) -> Result<SettlementOutcome, SettlementError> {
    if let Some(reason) = validate_evidence_envelope(evidence) {
        return Ok(SettlementOutcome::Rejected { reason });
    }

    let mut tx = pool.begin().await?;

    // 1. Deduplicate event key within (provider, mode, event_key).
    let event_payload = json!({
        "source": evidence.source.as_str(),
        "order_id": evidence.order_id,
        "merchant_ref": evidence.merchant_ref,
        "provider_ref": evidence.provider_ref,
        "outcome": evidence.outcome.as_str(),
        "amount_minor": evidence.amount_minor,
        "currency": evidence.currency,
        "paid_at": evidence.paid_at,
    });
    let inserted_event: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO payment_events (provider, mode, event_key, payload)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (provider, mode, event_key) DO NOTHING
         RETURNING id",
    )
    .bind(&evidence.provider)
    .bind(&evidence.mode)
    .bind(&evidence.event_key)
    .bind(event_payload)
    .fetch_optional(&mut *tx)
    .await?;

    if inserted_event.is_none() {
        tx.rollback().await?;
        return Ok(SettlementOutcome::DuplicateEvent);
    }

    // 2. Lock order first (consistent lock hierarchy: order -> attempt -> reservations -> inventory).
    let Some(order): Option<LockedOrder> = sqlx::query_as(
        "SELECT id, status, amount_minor, currency
         FROM orders
         WHERE id = $1
         FOR UPDATE",
    )
    .bind(evidence.order_id)
    .fetch_optional(&mut *tx)
    .await?
    else {
        tx.rollback().await?;
        return Ok(SettlementOutcome::Rejected {
            reason: "order not found",
        });
    };

    // 3. Lock matching attempt by (order_id, merchant_ref).
    let attempt: Option<LockedAttempt> = sqlx::query_as(
        "SELECT p.id AS attempt_id, p.status, p.provider_ref, p.expiry
         FROM payment_intents i
         JOIN payment_attempts p
           ON p.intent_id = i.id
          AND p.order_id = i.order_id
         WHERE i.order_id = $1
           AND i.merchant_ref = $2
           AND i.mode = $3
           AND p.provider = $4
         FOR UPDATE OF p",
    )
    .bind(order.id)
    .bind(&evidence.merchant_ref)
    .bind(&evidence.mode)
    .bind(&evidence.provider)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(attempt) = attempt else {
        if evidence.outcome == ProviderOutcome::Succeeded {
            record_anomaly(
                &mut tx,
                &order,
                None,
                AnomalyReason::MerchantRefMismatch,
                evidence,
            )
            .await?;
            tx.commit().await?;
            return Ok(SettlementOutcome::ReviewRequired {
                order_id: order.id,
                reason: AnomalyReason::MerchantRefMismatch,
            });
        }
        tx.rollback().await?;
        return Ok(SettlementOutcome::Rejected {
            reason: "merchant reference not found for order",
        });
    };

    // 4. Lock reservations and inventory in variant_id order.
    let reservations: Vec<LockedReservation> = sqlx::query_as(
        "SELECT variant_id, qty, state, original_deadline
         FROM inventory_reservations
         WHERE order_id = $1
         ORDER BY variant_id
         FOR UPDATE",
    )
    .bind(order.id)
    .fetch_all(&mut *tx)
    .await?;

    let inventory_lines: Vec<LockedInventoryLine> = sqlx::query_as(
        "SELECT oi.variant_id, oi.quantity AS order_qty, i.reserved
         FROM order_items oi
         JOIN inventory i ON i.variant_id = oi.variant_id
         WHERE oi.order_id = $1
         ORDER BY oi.variant_id
         FOR UPDATE OF i",
    )
    .bind(order.id)
    .fetch_all(&mut *tx)
    .await?;

    match evidence.outcome {
        ProviderOutcome::Pending => {
            tx.commit().await?;
            Ok(SettlementOutcome::IgnoredStale {
                order_id: order.id,
                order_status: order.status,
            })
        }
        ProviderOutcome::Failed | ProviderOutcome::Expired | ProviderOutcome::Cancelled => {
            // Never downgrade PAID order or SUCCEEDED attempt from stale/out-of-order events.
            if order.status == "PAID" || attempt.status == "SUCCEEDED" {
                tx.commit().await?;
                return Ok(SettlementOutcome::IgnoredStale {
                    order_id: order.id,
                    order_status: order.status,
                });
            }
            if let Some(ref existing_ref) = attempt.provider_ref
                && existing_ref != &evidence.provider_ref
            {
                tx.commit().await?;
                return Ok(SettlementOutcome::IgnoredStale {
                    order_id: order.id,
                    order_status: order.status,
                });
            }
            if matches!(attempt.status.as_str(), "FAILED" | "EXPIRED" | "CANCELLED") {
                tx.commit().await?;
                return Ok(SettlementOutcome::IgnoredStale {
                    order_id: order.id,
                    order_status: order.status,
                });
            }

            // Stripe's expire webhook may arrive before the cancellation caller
            // can commit its verified result. Preserve the attempt for that caller
            // until the original deadline, then allow ordinary reconciliation.
            if evidence.mode == STRIPE_MODE
                && evidence.outcome == ProviderOutcome::Expired
                && sqlx::query_scalar::<_, bool>(
                    "SELECT EXISTS (
                         SELECT 1 FROM method_change_requests m
                         JOIN inventory_reservations r ON r.order_id = m.order_id
                         WHERE m.from_attempt_id = $1 AND m.state = 'CANCELLING'
                           AND r.state = 'HELD' AND r.original_deadline > clock_timestamp()
                     )",
                )
                .bind(attempt.attempt_id)
                .fetch_one(&mut *tx)
                .await?
            {
                tx.rollback().await?;
                return Ok(SettlementOutcome::IgnoredStale {
                    order_id: order.id,
                    order_status: order.status,
                });
            }

            let terminal_status = evidence.outcome.as_str();
            sqlx::query(
                "UPDATE payment_attempts
                 SET status = $1,
                     provider_ref = COALESCE(provider_ref, $2),
                     artifact = NULL,
                     verified_at = GREATEST($3, created_at),
                     updated_at = statement_timestamp()
                 WHERE id = $4",
            )
            .bind(terminal_status)
            .bind(&evidence.provider_ref)
            .bind(evidence.observed_at)
            .bind(attempt.attempt_id)
            .execute(&mut *tx)
            .await?;

            tx.commit().await?;
            Ok(SettlementOutcome::TerminalRecorded {
                order_id: order.id,
                attempt_id: attempt.attempt_id,
                status: terminal_status.to_owned(),
            })
        }
        ProviderOutcome::Succeeded => {
            // If order is already PAID, verify whether this is an idempotent duplicate
            // (same provider_ref, amount, currency) or a conflicting second payment.
            let existing_settlement: Option<(String, i64, String)> = sqlx::query_as(
                "SELECT provider_ref, amount_minor, currency
                 FROM settlements
                 WHERE order_id = $1",
            )
            .bind(order.id)
            .fetch_optional(&mut *tx)
            .await?;

            if order.status == "PAID" || existing_settlement.is_some() {
                if let Some((settled_ref, settled_amount, settled_currency)) = existing_settlement {
                    if settled_ref == evidence.provider_ref
                        && settled_amount == evidence.amount_minor
                        && settled_currency == evidence.currency
                    {
                        tx.commit().await?;
                        return Ok(SettlementOutcome::AlreadyPaid);
                    }
                    let reason = if settled_ref != evidence.provider_ref {
                        AnomalyReason::DuplicateDifferentProviderRef
                    } else if settled_currency != evidence.currency {
                        AnomalyReason::CurrencyMismatch
                    } else {
                        AnomalyReason::AmountMismatch
                    };
                    // Preserve PAID on order; log anomaly for staff review without touching stock.
                    record_anomaly(&mut tx, &order, Some(attempt.attempt_id), reason, evidence)
                        .await?;
                    tx.commit().await?;
                    return Ok(SettlementOutcome::ReviewRequired {
                        order_id: order.id,
                        reason,
                    });
                }
                tx.commit().await?;
                return Ok(SettlementOutcome::AlreadyPaid);
            }

            // Validate evidence against committed order, attempt, and reservations.
            let paid_at = evidence
                .paid_at
                .expect("validated paid_at for succeeded outcome");

            if let Some(reason) = validate_success_against_order(
                &order,
                &attempt,
                &reservations,
                &inventory_lines,
                evidence,
                paid_at,
            ) {
                record_anomaly(&mut tx, &order, Some(attempt.attempt_id), reason, evidence).await?;
                tx.commit().await?;
                return Ok(SettlementOutcome::ReviewRequired {
                    order_id: order.id,
                    reason,
                });
            }

            // Atomic settlement: attempt -> SUCCEEDED, inventory reserved -> sold,
            // reservations HELD -> CONSUMED, order -> PAID, settlement row, paid outbox.
            sqlx::query(
                "UPDATE payment_attempts
                 SET status = 'SUCCEEDED',
                     provider_ref = $1,
                     artifact = NULL,
                     verified_at = GREATEST($2, created_at),
                     updated_at = statement_timestamp()
                 WHERE id = $3",
            )
            .bind(&evidence.provider_ref)
            .bind(evidence.observed_at)
            .bind(attempt.attempt_id)
            .execute(&mut *tx)
            .await?;

            sqlx::query(
                "UPDATE inventory i
                 SET reserved = i.reserved - r.qty,
                     sold = i.sold + r.qty,
                     updated_at = statement_timestamp()
                 FROM inventory_reservations r
                 WHERE r.order_id = $1
                   AND r.state = 'HELD'
                   AND i.variant_id = r.variant_id",
            )
            .bind(order.id)
            .execute(&mut *tx)
            .await?;

            sqlx::query(
                "UPDATE inventory_reservations
                 SET state = 'CONSUMED',
                     updated_at = statement_timestamp()
                 WHERE order_id = $1 AND state = 'HELD'",
            )
            .bind(order.id)
            .execute(&mut *tx)
            .await?;

            sqlx::query(
                "UPDATE orders
                 SET status = 'PAID',
                     updated_at = statement_timestamp()
                 WHERE id = $1",
            )
            .bind(order.id)
            .execute(&mut *tx)
            .await?;

            let settlement_id: Uuid = sqlx::query_scalar(
                "INSERT INTO settlements
                    (order_id, provider, mode, provider_ref, settled_at, amount_minor, currency)
                 VALUES ($1, $2, $3, $4, $5, $6, $7)
                 RETURNING id",
            )
            .bind(order.id)
            .bind(&evidence.provider)
            .bind(&evidence.mode)
            .bind(&evidence.provider_ref)
            .bind(paid_at)
            .bind(evidence.amount_minor)
            .bind(&evidence.currency)
            .fetch_one(&mut *tx)
            .await?;

            sqlx::query(
                "INSERT INTO outbox_jobs (kind, business_key, payload)
                 VALUES ('paid_notification', $1, $2)
                 ON CONFLICT (kind, business_key) DO NOTHING",
            )
            .bind(order.id.to_string())
            .bind(json!({
                "order_id": order.id,
                "settlement_id": settlement_id,
            }))
            .execute(&mut *tx)
            .await?;

            tx.commit().await?;
            Ok(SettlementOutcome::Settled {
                order_id: order.id,
                attempt_id: attempt.attempt_id,
                settlement_id,
            })
        }
    }
}

fn validate_evidence_envelope(evidence: &PaymentEvidence) -> Option<&'static str> {
    if !matches!(
        (evidence.provider.as_str(), evidence.mode.as_str()),
        (MOCK_PROVIDER, MOCK_MODE) | (STRIPE_PROVIDER, STRIPE_MODE)
    ) {
        return Some("unsupported payment provider and mode");
    }
    if evidence.event_key.trim().is_empty() {
        return Some("missing event_key");
    }
    if evidence.merchant_ref.trim().is_empty() {
        return Some("missing merchant_ref");
    }
    if evidence.provider_ref.trim().is_empty() {
        return Some("missing provider_ref");
    }
    if evidence.outcome == ProviderOutcome::Succeeded && evidence.paid_at.is_none() {
        return Some("succeeded evidence requires paid_at");
    }
    None
}

fn validate_success_against_order(
    order: &LockedOrder,
    attempt: &LockedAttempt,
    reservations: &[LockedReservation],
    inventory_lines: &[LockedInventoryLine],
    evidence: &PaymentEvidence,
    paid_at: DateTime<Utc>,
) -> Option<AnomalyReason> {
    if evidence.mode == STRIPE_MODE && attempt.status == "CANCELLED" {
        return Some(AnomalyReason::PaidAfterVerifiedCancellation);
    }
    if evidence.currency != order.currency {
        return Some(AnomalyReason::CurrencyMismatch);
    }
    if evidence.amount_minor != order.amount_minor {
        return Some(AnomalyReason::AmountMismatch);
    }
    if let Some(ref existing_ref) = attempt.provider_ref
        && existing_ref != &evidence.provider_ref
    {
        return Some(AnomalyReason::ProviderRefMismatch);
    }

    // Verify all order items have matching HELD reservations and sufficient reserved stock.
    if inventory_lines.is_empty() || reservations.len() != inventory_lines.len() {
        return Some(AnomalyReason::ReservationIncomplete);
    }
    let mut earliest_deadline: Option<DateTime<Utc>> = None;
    for (res, line) in reservations.iter().zip(inventory_lines.iter()) {
        if res.variant_id != line.variant_id
            || res.state != "HELD"
            || res.qty != line.order_qty
            || line.reserved < res.qty
        {
            return Some(AnomalyReason::ReservationIncomplete);
        }
        earliest_deadline = Some(match earliest_deadline {
            Some(current) => current.min(res.original_deadline),
            None => res.original_deadline,
        });
    }

    // Payment must have occurred at or before the attempt expiry / original reservation deadline.
    // Late notification/inquiry for an on-time payment is valid; payment after expiry goes to review.
    let deadline = match (attempt.expiry, earliest_deadline) {
        (Some(exp), Some(res_deadline)) => Some(exp.min(res_deadline)),
        (Some(exp), None) => Some(exp),
        (None, Some(res_deadline)) => Some(res_deadline),
        (None, None) => None,
    };
    if let Some(limit) = deadline
        && paid_at > limit
    {
        return Some(AnomalyReason::PaidAfterExpiry);
    }

    None
}

async fn record_anomaly(
    tx: &mut PgConnection,
    order: &LockedOrder,
    attempt_id: Option<Uuid>,
    reason: AnomalyReason,
    evidence: &PaymentEvidence,
) -> Result<(), sqlx::Error> {
    // Preserve PAID if the order is already paid; otherwise move to REVIEW_REQUIRED.
    if order.status != "PAID" {
        sqlx::query(
            "UPDATE orders
             SET status = 'REVIEW_REQUIRED',
                 updated_at = statement_timestamp()
             WHERE id = $1 AND status <> 'PAID'",
        )
        .bind(order.id)
        .execute(&mut *tx)
        .await?;

        if let Some(attempt_id) = attempt_id {
            sqlx::query(
                "UPDATE payment_attempts
                 SET status = 'REVIEW_REQUIRED',
                     artifact = NULL,
                     updated_at = statement_timestamp()
                 WHERE id = $1 AND status IN ('CREATED', 'PENDING', 'UNKNOWN')",
            )
            .bind(attempt_id)
            .execute(&mut *tx)
            .await?;
        }
    }

    sqlx::query(
        "INSERT INTO audit_logs
            (correlation_id, actor_type, actor_id, action, resource_type, resource_id, details)
         VALUES ($1, 'WORKER', 'settlement', 'PAYMENT_ANOMALY_REVIEW', 'order', $2, $3)",
    )
    .bind(Uuid::new_v4())
    .bind(order.id.to_string())
    .bind(json!({
        "reason": reason.as_str(),
        "source": evidence.source.as_str(),
        "event_key": evidence.event_key,
        "provider_ref": evidence.provider_ref,
        "amount_minor": evidence.amount_minor,
        "currency": evidence.currency,
        "order_status_preserved": order.status == "PAID",
    }))
    .execute(tx)
    .await?;

    Ok(())
}
