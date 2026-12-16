//! Authorize provider creation from an already committed checkout and worker claim.

use chrono::{DateTime, Utc};
use domain::payment::PaymentMethod;
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

/// The worker receives this binding when it claims the durable create job.
#[derive(Clone, Copy)]
pub struct PaymentJobClaim {
    pub job_id: Uuid,
    pub attempts: i32,
}

#[derive(FromRow)]
pub struct PaymentCreation {
    pub attempt_id: Uuid,
    pub order_id: Uuid,
    pub merchant_ref: String,
    pub idempotency_key: Uuid,
    pub amount_minor: i64,
    pub currency: String,
    pub expires_at: DateTime<Utc>,
    pub checked_at: DateTime<Utc>,
}

pub async fn authorize_creation(
    pool: &PgPool,
    claim: PaymentJobClaim,
    order_id: Uuid,
    confirmation_ref: Uuid,
    method: PaymentMethod,
) -> Result<Option<PaymentCreation>, sqlx::Error> {
    sqlx::query_as(
        "SELECT p.id AS attempt_id, o.id AS order_id, i.merchant_ref, i.idempotency_key,
                o.amount_minor, o.currency, held.expires_at, statement_timestamp() AS checked_at
         FROM outbox_jobs j
         JOIN payment_intents i ON j.business_key = i.id::text
              AND j.payload->>'intent_id' = i.id::text AND i.mode = 'mock'
         JOIN orders o ON o.id = i.order_id AND o.generation = i.generation
              AND o.status = 'PENDING_PAYMENT'
         JOIN consents c ON c.id = i.consent_id AND c.order_id = o.id
              AND c.generation = i.generation AND c.method = i.method
              AND c.owner_id = o.owner_id AND c.channel = o.channel
              AND c.quote_id = o.quote_id AND c.quote_version = o.quote_version
              AND c.amount_minor = o.amount_minor AND c.currency = o.currency
         JOIN carts cart ON cart.id = o.cart_id AND cart.session_id = c.session_id
         JOIN payment_attempts p ON p.intent_id = i.id AND p.order_id = o.id
              AND p.mode = i.mode AND p.provider = 'mock_provider'
              AND p.status IN ('CREATED', 'UNKNOWN') AND p.provider_ref IS NULL
         JOIN LATERAL (
             SELECT min(r.original_deadline) AS expires_at
             FROM order_items line LEFT JOIN inventory_reservations r
               ON r.order_id = line.order_id AND r.variant_id = line.variant_id
               AND r.qty = line.quantity AND r.state = 'HELD'
             WHERE line.order_id = o.id
             HAVING count(*) > 0 AND count(*) = count(r.variant_id)
         ) held ON held.expires_at > statement_timestamp()
         WHERE j.id = $1 AND j.kind = 'create_payment' AND j.state = 'PROCESSING'
           AND j.attempts = $2 AND j.lease_until > statement_timestamp()
           AND o.id = $3 AND c.confirmation_ref = $4 AND c.method = $5",
    )
    .bind(claim.job_id)
    .bind(claim.attempts)
    .bind(order_id)
    .bind(confirmation_ref)
    .bind(method.as_str())
    .fetch_optional(pool)
    .await
}
