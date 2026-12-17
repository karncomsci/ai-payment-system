//! Website-only payment method change (E17–E19, FH-006).
//!
//! Invariants:
//! - One cancellation request per `(order, generation)` is recorded before any provider call.
//! - Provider cancellation runs OUTSIDE database transactions and its verified result decides
//!   whether a new action may be issued on the SAME order, quote, and reservation set.
//! - A new action is bound to the opposite method and `generation + 1`, expiring no later
//!   than the existing reservation `hold_until`.
//! - Confirming the new action atomically creates the new consent, intent/key, attempt, and
//!   provider outbox job and advances `orders.generation` without adding orders or holds.
//! - Paid, failed, ambiguous, or unsupported cancellation never creates a new intent.

use std::future::Future;

use chrono::{DateTime, Duration, Utc};
use domain::payment::STRIPE_CREATION_LEAD_MINUTES;
use serde_json::json;
use sqlx::{FromRow, PgConnection, PgPool};
use uuid::Uuid;

use crate::cart::cart_scope;
use crate::checkout::queue_payment;
use crate::identity::Principal;
use crate::settlement::{
    EvidenceSource, MOCK_MODE, MOCK_PROVIDER, PaymentEvidence, ProviderOutcome, STRIPE_MODE,
    STRIPE_PROVIDER, SettlementError, apply_payment_evidence,
};

pub use domain::payment::PaymentMethod;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProviderPaymentStatus {
    Pending,
    Succeeded,
    Failed,
    Expired,
    Cancelled,
}

/// Verified provider state returned by the cancellation adapter.
#[derive(Clone, Debug)]
pub struct ProviderPayment {
    pub provider_ref: String,
    pub merchant_ref: String,
    pub order_id: Uuid,
    pub amount_minor: i64,
    pub currency: String,
    pub status: ProviderPaymentStatus,
    pub paid_at: Option<DateTime<Utc>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CancellationError;

pub trait CancellationGateway {
    fn cancel_pending(
        &self,
        merchant_ref: &str,
        now: DateTime<Utc>,
    ) -> impl Future<Output = Result<Option<ProviderPayment>, CancellationError>> + Send;
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ChangeView {
    Cancelling,
    AwaitingConfirmation {
        method: PaymentMethod,
        action_ref: Uuid,
        expires_at: DateTime<Utc>,
    },
    Blocked,
}

#[derive(Debug, thiserror::Error)]
pub enum ChangeError {
    #[error("order not found")]
    NotFound,
    #[error("confirmation action is invalid or does not match")]
    InvalidAction,
    #[error("{0}")]
    BadRequest(&'static str),
    #[error("{0}")]
    Conflict(&'static str),
    #[error("confirmation action has expired")]
    Expired,
    #[error(transparent)]
    Settlement(#[from] SettlementError),
    #[error("method change database operation failed: {0}")]
    Database(#[from] sqlx::Error),
}

#[derive(FromRow)]
struct OrderRow {
    id: Uuid,
    quote_id: Uuid,
    quote_version: i64,
    cart_id: Uuid,
    cart_version: i64,
    session_id: Uuid,
    owner_id: Uuid,
    channel: String,
    generation: i64,
    status: String,
    methods: Vec<String>,
}

#[derive(FromRow)]
struct AttemptRow {
    id: Uuid,
    status: String,
    method: String,
    merchant_ref: String,
}

#[derive(FromRow)]
struct ChangeRequestRow {
    id: Uuid,
    from_attempt_id: Uuid,
    to_method: String,
    state: String,
}

#[derive(FromRow)]
struct ActionRow {
    id: Uuid,
    session_id: Uuid,
    owner_id: Uuid,
    channel: String,
    quote_id: Uuid,
    quote_version: i64,
    cart_id: Uuid,
    cart_version: i64,
    method: String,
    generation: i64,
    expires_at: DateTime<Utc>,
}

fn parse_method(raw: &str) -> Result<PaymentMethod, ChangeError> {
    raw.parse()
        .map_err(|()| sqlx::Error::Protocol("invalid payment method".into()).into())
}

async fn session_now(
    connection: &mut PgConnection,
    session_id: Uuid,
) -> Result<DateTime<Utc>, ChangeError> {
    sqlx::query_scalar(
        "WITH instant AS MATERIALIZED (SELECT clock_timestamp() AS now)
         SELECT now FROM instant, sessions WHERE id = $1 AND now < expires_at",
    )
    .bind(session_id)
    .fetch_optional(connection)
    .await?
    .ok_or(ChangeError::InvalidAction)
}

async fn db_now(pool: &PgPool) -> Result<DateTime<Utc>, ChangeError> {
    sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(pool)
        .await
        .map_err(ChangeError::from)
}

async fn lock_owned_order(
    connection: &mut PgConnection,
    order_id: Uuid,
    owner_id: Uuid,
    session_id: Uuid,
) -> Result<Option<OrderRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT o.id, o.quote_id, o.quote_version, o.cart_id, o.cart_version,
                c.session_id, o.owner_id, o.channel, o.generation, o.status, q.methods
         FROM orders o
         JOIN carts c ON c.id = o.cart_id
         JOIN quotes q ON q.id = o.quote_id
         WHERE o.id = $1
           AND o.owner_id = $2
           AND o.channel = 'WEB'
           AND c.session_id = $3
         FOR UPDATE OF o",
    )
    .bind(order_id)
    .bind(owner_id)
    .bind(session_id)
    .fetch_optional(connection)
    .await
}

async fn load_owned_order(
    connection: &mut PgConnection,
    order_id: Uuid,
    owner_id: Uuid,
    session_id: Uuid,
) -> Result<Option<OrderRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT o.id, o.quote_id, o.quote_version, o.cart_id, o.cart_version,
                c.session_id, o.owner_id, o.channel, o.generation, o.status, q.methods
         FROM orders o
         JOIN carts c ON c.id = o.cart_id
         JOIN quotes q ON q.id = o.quote_id
         WHERE o.id = $1
           AND o.owner_id = $2
           AND o.channel = 'WEB'
           AND c.session_id = $3",
    )
    .bind(order_id)
    .bind(owner_id)
    .bind(session_id)
    .fetch_optional(connection)
    .await
}

/// Return the earliest `hold_until` only when every order item has exactly one HELD reservation.
async fn change_deadline(
    connection: &mut PgConnection,
    order_id: Uuid,
    method: PaymentMethod,
) -> Result<Option<DateTime<Utc>>, sqlx::Error> {
    let held: Option<DateTime<Utc>> = sqlx::query_scalar(
        "SELECT CASE
             WHEN count(*) > 0
              AND count(*) = (SELECT count(*) FROM order_items WHERE order_id = $1)
              AND bool_and(state = 'HELD')
             THEN min(CASE WHEN $2 THEN least(hold_until, original_deadline) ELSE hold_until END)
             ELSE NULL::timestamptz
         END
         FROM inventory_reservations
         WHERE order_id = $1",
    )
    .bind(order_id)
    .bind(method.is_stripe())
    .fetch_one(connection)
    .await?;
    Ok(held.map(|deadline| {
        if method.is_stripe() {
            deadline - Duration::minutes(STRIPE_CREATION_LEAD_MINUTES)
        } else {
            deadline
        }
    }))
}

async fn insert_change_action(
    connection: &mut PgConnection,
    order: &OrderRow,
    method: PaymentMethod,
    now: DateTime<Utc>,
    expires_at: DateTime<Utc>,
) -> Result<Uuid, sqlx::Error> {
    let action_ref = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO confirmation_actions (
             action_hash, session_id, owner_id, channel, quote_id, quote_version,
             cart_id, cart_version, method, purpose, generation, order_id,
             created_at, expires_at
         ) VALUES (
             sha256(uuid_send($1)), $2, $3, $4, $5, $6,
             $7, $8, $9, 'METHOD_CHANGE', $10, $11,
             $12, $13
         )",
    )
    .bind(action_ref)
    .bind(order.session_id)
    .bind(order.owner_id)
    .bind(&order.channel)
    .bind(order.quote_id)
    .bind(order.quote_version)
    .bind(order.cart_id)
    .bind(order.cart_version)
    .bind(method.as_str())
    .bind(order.generation + 1)
    .bind(order.id)
    .bind(now)
    .bind(expires_at)
    .execute(connection)
    .await?;
    Ok(action_ref)
}

async fn mint_action(
    connection: &mut PgConnection,
    order: &OrderRow,
    method: PaymentMethod,
    now: DateTime<Utc>,
) -> Result<(Uuid, DateTime<Utc>), ChangeError> {
    let Some(deadline) = change_deadline(connection, order.id, method).await? else {
        return Err(ChangeError::Conflict(
            "reservation is not available for a method change",
        ));
    };
    if deadline <= now {
        return Err(ChangeError::Expired);
    }
    let action_ref = insert_change_action(connection, order, method, now, deadline).await?;
    Ok((action_ref, deadline))
}

/// POST /orders/{id}/method-change — record one cancellation per generation, cancel outside
/// any transaction, then verify and issue the next-method action only when verified CANCELLED.
pub async fn request_change<G: CancellationGateway>(
    pool: &PgPool,
    principal: &Principal<'_>,
    order_id: Uuid,
    payment_attempt_id: Uuid,
    requested_method: PaymentMethod,
    gateway: &G,
) -> Result<ChangeView, ChangeError> {
    let (session_id, owner_id, channel) = cart_scope(principal).ok_or(ChangeError::NotFound)?;
    if channel != "WEB" {
        return Err(ChangeError::NotFound);
    }

    let mut tx = pool.begin().await?;
    let Some(order) = lock_owned_order(&mut tx, order_id, owner_id, session_id).await? else {
        return Err(ChangeError::NotFound);
    };
    let now = session_now(&mut tx, session_id).await?;
    if order.status != "PENDING_PAYMENT" {
        return Err(ChangeError::Conflict("order is not awaiting payment"));
    }

    let existing: Option<ChangeRequestRow> = sqlx::query_as(
        "SELECT id, from_attempt_id, to_method, state
         FROM method_change_requests
         WHERE order_id = $1 AND generation = $2
         FOR UPDATE",
    )
    .bind(order.id)
    .bind(order.generation)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(existing) = existing {
        if existing.from_attempt_id != payment_attempt_id
            || existing.to_method != requested_method.as_str()
        {
            return Err(ChangeError::Conflict(
                "a different method change already exists for this order generation",
            ));
        }
        return match existing.state.as_str() {
            "AWAITING_CONFIRMATION" => {
                let (action_ref, expires_at) =
                    mint_action(&mut tx, &order, requested_method, now).await?;
                tx.commit().await?;
                Ok(ChangeView::AwaitingConfirmation {
                    method: requested_method,
                    action_ref,
                    expires_at,
                })
            }
            "CANCELLING" => Ok(ChangeView::Cancelling),
            _ => Err(ChangeError::Conflict("method change is blocked")),
        };
    }

    let attempt: Option<AttemptRow> = sqlx::query_as(
        "SELECT p.id, p.status, i.method, i.merchant_ref
         FROM payment_intents i
         JOIN payment_attempts p ON p.intent_id = i.id AND p.order_id = i.order_id
         WHERE i.order_id = $1 AND i.generation = $2
         ORDER BY p.created_at DESC
         LIMIT 1",
    )
    .bind(order.id)
    .bind(order.generation)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(attempt) = attempt else {
        return Err(ChangeError::Conflict("current payment attempt not found"));
    };
    if attempt.id != payment_attempt_id {
        return Err(ChangeError::Conflict(
            "payment attempt is not the current attempt",
        ));
    }
    let current_method = parse_method(&attempt.method)?;
    if current_method.is_stripe() != requested_method.is_stripe() {
        return Err(ChangeError::NotFound);
    }
    if current_method == requested_method {
        return Err(ChangeError::BadRequest(
            "requested method is already the current method",
        ));
    }
    if requested_method.is_stripe() {
        if attempt.status == "CREATED" {
            return Err(ChangeError::Conflict(
                "Stripe checkout has not been created",
            ));
        }
        if !order
            .methods
            .iter()
            .any(|method| method == requested_method.as_str())
        {
            return Err(ChangeError::Conflict(
                "payment method was not offered in this quote",
            ));
        }
        if change_deadline(&mut tx, order.id, requested_method)
            .await?
            .is_none_or(|deadline| deadline <= now)
        {
            return Err(ChangeError::Expired);
        }
    }

    // An unknown payment must be reviewed; never issue a new method action.
    if attempt.status == "UNKNOWN" {
        insert_blocked_request(&mut tx, &order, attempt.id, requested_method).await?;
        sqlx::query(
            "UPDATE orders SET status = 'REVIEW_REQUIRED', updated_at = statement_timestamp()
             WHERE id = $1 AND status = 'PENDING_PAYMENT'",
        )
        .bind(order.id)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE payment_attempts
             SET status = 'REVIEW_REQUIRED', artifact = NULL, updated_at = statement_timestamp()
             WHERE id = $1 AND status IN ('CREATED', 'PENDING', 'UNKNOWN')",
        )
        .bind(attempt.id)
        .execute(&mut *tx)
        .await?;
        insert_review_audit(&mut tx, order.id, attempt.id, "UNKNOWN_BEFORE_CANCEL").await?;
        tx.commit().await?;
        return Ok(ChangeView::Blocked);
    }
    if attempt.status != "PENDING" && attempt.status != "CREATED" {
        return Err(ChangeError::Conflict(
            "current payment attempt cannot be cancelled",
        ));
    }

    let request_id: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO method_change_requests (
             order_id, generation, from_attempt_id, to_method, state, created_at, updated_at
         ) VALUES ($1, $2, $3, $4, 'CANCELLING', $5, $5)
         ON CONFLICT (order_id, generation) DO NOTHING
         RETURNING id",
    )
    .bind(order.id)
    .bind(order.generation)
    .bind(attempt.id)
    .bind(requested_method.as_str())
    .bind(now)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(request_id) = request_id else {
        return Err(ChangeError::Conflict(
            "a method change request already exists for this generation",
        ));
    };
    let merchant_ref = attempt.merchant_ref.clone();
    tx.commit().await?;

    // Provider cancellation happens outside any database transaction.
    let observed_at = db_now(pool).await.unwrap_or(now);
    let outcome = gateway.cancel_pending(&merchant_ref, observed_at).await;
    apply_cancellation_outcome(
        pool,
        session_id,
        owner_id,
        order.id,
        request_id,
        attempt.id,
        requested_method,
        outcome,
        Utc::now(),
    )
    .await
}

async fn insert_blocked_request(
    connection: &mut PgConnection,
    order: &OrderRow,
    from_attempt_id: Uuid,
    to_method: PaymentMethod,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO method_change_requests (
             order_id, generation, from_attempt_id, to_method, state, resolved_at
         ) VALUES ($1, $2, $3, $4, 'BLOCKED', statement_timestamp())
         ON CONFLICT (order_id, generation) DO NOTHING",
    )
    .bind(order.id)
    .bind(order.generation)
    .bind(from_attempt_id)
    .bind(to_method.as_str())
    .execute(connection)
    .await?;
    Ok(())
}

async fn insert_review_audit(
    connection: &mut PgConnection,
    order_id: Uuid,
    attempt_id: Uuid,
    reason: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO audit_logs
             (correlation_id, actor_type, actor_id, action, resource_type, resource_id, details)
         VALUES ($1, 'SYSTEM', 'method_change', 'METHOD_CHANGE_UNKNOWN_REVIEW_REQUIRED',
                 'order', $2, $3)",
    )
    .bind(Uuid::new_v4())
    .bind(order_id.to_string())
    .bind(json!({
        "attempt_id": attempt_id,
        "reason": reason,
    }))
    .execute(connection)
    .await?;
    Ok(())
}

async fn mark_request_blocked(
    connection: &mut PgConnection,
    request_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE method_change_requests
         SET state = 'BLOCKED',
             resolved_at = COALESCE(resolved_at, statement_timestamp()),
             updated_at = statement_timestamp()
         WHERE id = $1 AND state = 'CANCELLING'",
    )
    .bind(request_id)
    .execute(connection)
    .await?;
    Ok(())
}

async fn evidence_outcome(
    pool: &PgPool,
    order: &OrderRow,
    payment: &ProviderPayment,
    method: PaymentMethod,
    outcome: ProviderOutcome,
    observed_at: DateTime<Utc>,
) -> Result<(), ChangeError> {
    let label = match outcome {
        ProviderOutcome::Succeeded => "succeeded",
        ProviderOutcome::Failed => "failed",
        ProviderOutcome::Expired => "expired",
        ProviderOutcome::Cancelled => "cancelled",
        ProviderOutcome::Pending => "pending",
    };
    let (mode, provider) = if method.is_stripe() {
        (STRIPE_MODE, STRIPE_PROVIDER)
    } else {
        (MOCK_MODE, MOCK_PROVIDER)
    };
    let evidence = PaymentEvidence {
        source: EvidenceSource::Inquiry,
        event_key: format!(
            "method-change:{}:{label}:{}",
            order.id, payment.provider_ref
        ),
        provider: provider.to_owned(),
        mode: mode.to_owned(),
        merchant_ref: payment.merchant_ref.clone(),
        provider_ref: payment.provider_ref.clone(),
        order_id: payment.order_id,
        amount_minor: payment.amount_minor,
        currency: payment.currency.clone(),
        outcome,
        paid_at: payment.paid_at,
        observed_at,
    };
    if payment.order_id != order.id {
        return Err(ChangeError::Conflict(
            "provider evidence does not match the order",
        ));
    }
    let _ = apply_payment_evidence(pool, &evidence).await?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn apply_cancellation_outcome(
    pool: &PgPool,
    session_id: Uuid,
    owner_id: Uuid,
    order_id: Uuid,
    request_id: Uuid,
    attempt_id: Uuid,
    to_method: PaymentMethod,
    outcome: Result<Option<ProviderPayment>, CancellationError>,
    observed_at: DateTime<Utc>,
) -> Result<ChangeView, ChangeError> {
    match outcome {
        Err(_) | Ok(None) => finish_ambiguous(pool, order_id, request_id, attempt_id).await,
        Ok(Some(payment)) => match payment.status {
            ProviderPaymentStatus::Succeeded => {
                // Settle via verified inquiry evidence before blocking the change.
                let mut tx = pool.begin().await?;
                let Some(order) = lock_owned_order(&mut tx, order_id, owner_id, session_id).await?
                else {
                    return Err(ChangeError::NotFound);
                };
                tx.commit().await?;
                evidence_outcome(
                    pool,
                    &order,
                    &payment,
                    to_method,
                    ProviderOutcome::Succeeded,
                    observed_at,
                )
                .await?;
                finish_blocked(pool, order_id, request_id).await
            }
            ProviderPaymentStatus::Failed | ProviderPaymentStatus::Expired => {
                let mut tx = pool.begin().await?;
                let Some(order) = lock_owned_order(&mut tx, order_id, owner_id, session_id).await?
                else {
                    return Err(ChangeError::NotFound);
                };
                tx.commit().await?;
                let outcome = if payment.status == ProviderPaymentStatus::Failed {
                    ProviderOutcome::Failed
                } else {
                    ProviderOutcome::Expired
                };
                evidence_outcome(pool, &order, &payment, to_method, outcome, observed_at).await?;
                finish_blocked(pool, order_id, request_id).await
            }
            ProviderPaymentStatus::Pending => finish_blocked(pool, order_id, request_id).await,
            ProviderPaymentStatus::Cancelled => {
                finish_verified_cancel(
                    pool, session_id, owner_id, order_id, request_id, attempt_id, to_method,
                    &payment,
                )
                .await
            }
        },
    }
}

async fn finish_blocked(
    pool: &PgPool,
    order_id: Uuid,
    request_id: Uuid,
) -> Result<ChangeView, ChangeError> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT id FROM orders WHERE id = $1 FOR UPDATE")
        .bind(order_id)
        .execute(&mut *tx)
        .await?;
    mark_request_blocked(&mut tx, request_id).await?;
    tx.commit().await?;
    Ok(ChangeView::Blocked)
}

async fn finish_ambiguous(
    pool: &PgPool,
    order_id: Uuid,
    request_id: Uuid,
    attempt_id: Uuid,
) -> Result<ChangeView, ChangeError> {
    let mut tx = pool.begin().await?;
    let order_status: Option<String> =
        sqlx::query_scalar("SELECT status FROM orders WHERE id = $1 FOR UPDATE")
            .bind(order_id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some(order_status) = order_status else {
        return Err(ChangeError::NotFound);
    };
    let state: Option<String> =
        sqlx::query_scalar("SELECT state FROM method_change_requests WHERE id = $1 FOR UPDATE")
            .bind(request_id)
            .fetch_optional(&mut *tx)
            .await?;
    match state.as_deref() {
        Some("CANCELLING") => {
            mark_request_blocked(&mut tx, request_id).await?;
            if order_status == "PENDING_PAYMENT" {
                sqlx::query(
                    "UPDATE orders SET status = 'REVIEW_REQUIRED', updated_at = statement_timestamp()
                     WHERE id = $1 AND status = 'PENDING_PAYMENT'",
                )
                .bind(order_id)
                .execute(&mut *tx)
                .await?;
                sqlx::query(
                    "UPDATE payment_attempts
                     SET status = 'REVIEW_REQUIRED', artifact = NULL,
                         updated_at = statement_timestamp()
                     WHERE id = $1 AND status IN ('CREATED', 'PENDING', 'UNKNOWN')",
                )
                .bind(attempt_id)
                .execute(&mut *tx)
                .await?;
                insert_review_audit(&mut tx, order_id, attempt_id, "CANCEL_RESULT_UNKNOWN").await?;
            }
        }
        Some("AWAITING_CONFIRMATION") => {
            // A concurrent resolver already verified CANCELLED; keep the awaiting state.
            tx.commit().await?;
            return Ok(ChangeView::Blocked);
        }
        _ => {}
    }
    tx.commit().await?;
    Ok(ChangeView::Blocked)
}

#[allow(clippy::too_many_arguments)]
async fn finish_verified_cancel(
    pool: &PgPool,
    session_id: Uuid,
    owner_id: Uuid,
    order_id: Uuid,
    request_id: Uuid,
    attempt_id: Uuid,
    to_method: PaymentMethod,
    payment: &ProviderPayment,
) -> Result<ChangeView, ChangeError> {
    let mut tx = pool.begin().await?;
    let Some(order) = lock_owned_order(&mut tx, order_id, owner_id, session_id).await? else {
        return Err(ChangeError::NotFound);
    };
    let now = session_now(&mut tx, session_id).await?;
    let state: Option<String> =
        sqlx::query_scalar("SELECT state FROM method_change_requests WHERE id = $1 FOR UPDATE")
            .bind(request_id)
            .fetch_optional(&mut *tx)
            .await?;
    match state.as_deref() {
        Some("AWAITING_CONFIRMATION") => {
            if order.status != "PENDING_PAYMENT" {
                tx.commit().await?;
                return Ok(ChangeView::Blocked);
            }
            let (action_ref, expires_at) = mint_action(&mut tx, &order, to_method, now).await?;
            tx.commit().await?;
            return Ok(ChangeView::AwaitingConfirmation {
                method: to_method,
                action_ref,
                expires_at,
            });
        }
        Some("BLOCKED") | None => {
            tx.commit().await?;
            return Ok(ChangeView::Blocked);
        }
        _ => {}
    }
    if order.status != "PENDING_PAYMENT" {
        mark_request_blocked(&mut tx, request_id).await?;
        tx.commit().await?;
        return Ok(ChangeView::Blocked);
    }

    let updated = sqlx::query(
        "UPDATE payment_attempts p
         SET status = 'CANCELLED',
             artifact = NULL,
             provider_ref = COALESCE(p.provider_ref, $1),
             verified_at = GREATEST($2, p.created_at),
             updated_at = statement_timestamp()
         FROM payment_intents i, orders o
         WHERE p.id = $3 AND p.status IN ('CREATED', 'PENDING', 'UNKNOWN')
           AND p.intent_id = i.id AND i.merchant_ref = $4 AND i.generation = o.generation
           AND o.id = p.order_id AND o.id = $5 AND o.id = $6
           AND o.amount_minor = $7 AND o.currency = $8
           AND (p.provider_ref IS NULL OR p.provider_ref = $1)",
    )
    .bind(&payment.provider_ref)
    .bind(now)
    .bind(attempt_id)
    .bind(&payment.merchant_ref)
    .bind(order.id)
    .bind(payment.order_id)
    .bind(payment.amount_minor)
    .bind(&payment.currency)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() != 1 {
        tx.rollback().await?;
        return finish_ambiguous(pool, order_id, request_id, attempt_id).await;
    }

    let deadline = change_deadline(&mut tx, order.id, to_method).await?;
    let Some(deadline) = deadline.filter(|deadline| *deadline > now) else {
        mark_request_blocked(&mut tx, request_id).await?;
        tx.commit().await?;
        return Ok(ChangeView::Blocked);
    };

    sqlx::query(
        "UPDATE method_change_requests
         SET state = 'AWAITING_CONFIRMATION', updated_at = statement_timestamp()
         WHERE id = $1",
    )
    .bind(request_id)
    .execute(&mut *tx)
    .await?;
    let action_ref = insert_change_action(&mut tx, &order, to_method, now, deadline).await?;
    tx.commit().await?;
    Ok(ChangeView::AwaitingConfirmation {
        method: to_method,
        action_ref,
        expires_at: deadline,
    })
}

/// GET /orders/{id}/method-change — resolve cancellation outside any transaction and
/// return a fresh action for the awaiting generation, or report BLOCKED.
pub async fn change_status<G: CancellationGateway>(
    pool: &PgPool,
    principal: &Principal<'_>,
    order_id: Uuid,
    gateway: &G,
) -> Result<ChangeView, ChangeError> {
    let (session_id, owner_id, channel) = cart_scope(principal).ok_or(ChangeError::NotFound)?;
    if channel != "WEB" {
        return Err(ChangeError::NotFound);
    }

    let mut conn = pool.acquire().await?;
    let Some(order) = load_owned_order(&mut conn, order_id, owner_id, session_id).await? else {
        return Err(ChangeError::NotFound);
    };
    drop(conn);

    let Some(request): Option<ChangeRequestRow> = sqlx::query_as(
        "SELECT id, from_attempt_id, to_method, state
         FROM method_change_requests
         WHERE order_id = $1 AND generation = $2",
    )
    .bind(order.id)
    .bind(order.generation)
    .fetch_optional(pool)
    .await?
    else {
        return Err(ChangeError::NotFound);
    };

    match request.state.as_str() {
        "BLOCKED" => Ok(ChangeView::Blocked),
        "AWAITING_CONFIRMATION" => {
            let to_method = parse_method(&request.to_method)?;
            let mut tx = pool.begin().await?;
            let Some(order) = lock_owned_order(&mut tx, order_id, owner_id, session_id).await?
            else {
                return Err(ChangeError::NotFound);
            };
            let now = session_now(&mut tx, session_id).await?;
            if order.status != "PENDING_PAYMENT" {
                tx.commit().await?;
                return Ok(ChangeView::Blocked);
            }
            let (action_ref, expires_at) = mint_action(&mut tx, &order, to_method, now).await?;
            tx.commit().await?;
            Ok(ChangeView::AwaitingConfirmation {
                method: to_method,
                action_ref,
                expires_at,
            })
        }
        "CANCELLING" => {
            let to_method = parse_method(&request.to_method)?;
            let (merchant_ref, attempt_id): (String, Uuid) = sqlx::query_as(
                "SELECT i.merchant_ref, m.from_attempt_id
                 FROM method_change_requests m
                 JOIN payment_attempts p ON p.id = m.from_attempt_id
                 JOIN payment_intents i ON i.id = p.intent_id
                 WHERE m.id = $1",
            )
            .bind(request.id)
            .fetch_one(pool)
            .await?;
            let observed_at = db_now(pool).await?;
            let outcome = gateway.cancel_pending(&merchant_ref, observed_at).await;
            apply_cancellation_outcome(
                pool,
                session_id,
                owner_id,
                order_id,
                request.id,
                attempt_id,
                to_method,
                outcome,
                Utc::now(),
            )
            .await
        }
        _ => Err(ChangeError::Database(sqlx::Error::Protocol(
            "invalid method_change_requests state".into(),
        ))),
    }
}

/// POST /orders/{id}/method-change/confirm — confirm a fresh method-change action.
/// Replaying an action for the already-applied generation returns the existing payment.
pub async fn confirm_change(
    pool: &PgPool,
    principal: &Principal<'_>,
    order_id: Uuid,
    action_ref: Uuid,
    requested_method: PaymentMethod,
) -> Result<(), ChangeError> {
    let (session_id, owner_id, channel) =
        cart_scope(principal).ok_or(ChangeError::InvalidAction)?;
    if channel != "WEB" {
        return Err(ChangeError::InvalidAction);
    }

    let mut tx = pool.begin().await?;
    let action: Option<ActionRow> = sqlx::query_as(
        "SELECT id, session_id, owner_id, channel, quote_id, quote_version,
                cart_id, cart_version, method, generation, expires_at
         FROM confirmation_actions
         WHERE action_hash = sha256(uuid_send($1))
           AND session_id = $2
           AND owner_id = $3
           AND channel = $4
           AND order_id = $5
           AND method = $6
           AND purpose = 'METHOD_CHANGE'",
    )
    .bind(action_ref)
    .bind(session_id)
    .bind(owner_id)
    .bind(channel)
    .bind(order_id)
    .bind(requested_method.as_str())
    .fetch_optional(&mut *tx)
    .await?;
    let Some(action) = action else {
        return Err(ChangeError::InvalidAction);
    };

    let Some(order) = lock_owned_order(&mut tx, order_id, owner_id, session_id).await? else {
        return Err(ChangeError::NotFound);
    };
    let now = session_now(&mut tx, session_id).await?;

    // Replaying an action whose generation was already applied returns the existing payment.
    if order.generation == action.generation {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(
                 SELECT 1 FROM payment_intents
                 WHERE order_id = $1 AND generation = $2 AND method = $3
             )",
        )
        .bind(order.id)
        .bind(action.generation)
        .bind(&action.method)
        .fetch_one(&mut *tx)
        .await?;
        if !exists {
            return Err(ChangeError::InvalidAction);
        }
        tx.commit().await?;
        return Ok(());
    }
    if action.generation <= order.generation || action.generation != order.generation + 1 {
        return Err(ChangeError::InvalidAction);
    }
    if now >= action.expires_at {
        return Err(ChangeError::Expired);
    }
    if action.session_id != session_id
        || action.owner_id != owner_id
        || action.channel != channel
        || action.quote_id != order.quote_id
        || action.quote_version != order.quote_version
        || action.cart_id != order.cart_id
        || action.cart_version != order.cart_version
    {
        return Err(ChangeError::InvalidAction);
    }
    if order.status != "PENDING_PAYMENT" {
        return Err(ChangeError::Conflict("order is not awaiting payment"));
    }

    let request: Option<ChangeRequestRow> = sqlx::query_as(
        "SELECT id, from_attempt_id, to_method, state
         FROM method_change_requests
         WHERE order_id = $1 AND generation = $2
         FOR UPDATE",
    )
    .bind(order.id)
    .bind(order.generation)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(request) = request else {
        return Err(ChangeError::InvalidAction);
    };
    if request.state != "AWAITING_CONFIRMATION" || request.to_method != action.method {
        return Err(ChangeError::InvalidAction);
    }

    let old_attempt: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT p.id, p.status
         FROM payment_intents i
         JOIN payment_attempts p ON p.intent_id = i.id AND p.order_id = i.order_id
         WHERE i.order_id = $1 AND i.generation = $2
         ORDER BY p.created_at DESC
         LIMIT 1",
    )
    .bind(order.id)
    .bind(order.generation)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((old_attempt_id, old_status)) = old_attempt else {
        return Err(ChangeError::InvalidAction);
    };
    if old_attempt_id != request.from_attempt_id || old_status != "CANCELLED" {
        return Err(ChangeError::InvalidAction);
    }
    let blocking: bool = sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1 FROM payment_attempts
             WHERE order_id = $1
               AND status IN ('CREATED', 'PENDING', 'UNKNOWN', 'REVIEW_REQUIRED', 'SUCCEEDED')
         )",
    )
    .bind(order.id)
    .fetch_one(&mut *tx)
    .await?;
    if blocking {
        return Err(ChangeError::Conflict(
            "another payment attempt is still active",
        ));
    }
    let settled: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM settlements WHERE order_id = $1)")
            .bind(order.id)
            .fetch_one(&mut *tx)
            .await?;
    if settled {
        return Err(ChangeError::Conflict("order is already settled"));
    }

    let Some(deadline) = change_deadline(&mut tx, order.id, requested_method).await? else {
        return Err(ChangeError::Conflict(
            "reservation is not available for method change",
        ));
    };
    if deadline <= now {
        return Err(ChangeError::Expired);
    }
    if action.expires_at > deadline {
        return Err(ChangeError::InvalidAction);
    }

    let action_id = action.id;
    let confirmation_generation = action.generation;
    let consent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO consents (
             action_id, order_id, session_id, owner_id, channel, quote_id, quote_version,
             generation, purpose, method, amount_minor, currency, confirmed_at, expires_at
         )
         SELECT a.id, o.id, a.session_id, a.owner_id, a.channel, a.quote_id, a.quote_version,
                a.generation, a.purpose, a.method, o.amount_minor, o.currency, $1, a.expires_at
         FROM confirmation_actions a
         JOIN orders o ON o.id = $2
         WHERE a.id = $3
         RETURNING id",
    )
    .bind(now)
    .bind(order.id)
    .bind(action_id)
    .fetch_one(&mut *tx)
    .await?;

    queue_payment(
        &mut tx,
        order.id,
        consent_id,
        confirmation_generation,
        requested_method,
    )
    .await?;

    let updated = sqlx::query(
        "UPDATE orders
         SET generation = $1, updated_at = statement_timestamp()
         WHERE id = $2 AND generation = $3",
    )
    .bind(confirmation_generation)
    .bind(order.id)
    .bind(order.generation)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if updated != 1 {
        return Err(ChangeError::Conflict(
            "order generation changed concurrently",
        ));
    }

    sqlx::query(
        "UPDATE method_change_requests
         SET resolved_at = COALESCE(resolved_at, statement_timestamp()),
             updated_at = statement_timestamp()
         WHERE id = $1",
    )
    .bind(request.id)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(())
}
