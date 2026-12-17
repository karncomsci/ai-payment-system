//! First-purchase confirmation, shared by Website and LINE transports.

use chrono::{DateTime, Utc};
use sqlx::{FromRow, PgConnection, PgPool};
use uuid::Uuid;

use crate::cart::{CartError, cart_scope, lock_cart};
use crate::identity::Principal;
use crate::inventory::{lock_quote_inventory, reserve_order_items};
use crate::quote::{QuoteError, fresh_quote};

pub use domain::payment::PaymentMethod;

#[derive(Clone, Copy)]
pub struct ConfirmCheckout {
    pub quote_id: Uuid,
    pub quote_version: i64,
    pub action_ref: Uuid,
    pub method: PaymentMethod,
}

/// Internal result. The transport exposes only fields allowed by the order contract.
#[derive(Debug, FromRow)]
pub struct CheckoutResult {
    pub order_id: Uuid,
    pub status: String,
    pub amount_minor: i64,
    pub currency: String,
    pub payment_intent_id: Uuid,
    pub idempotency_key: Uuid,
}

#[derive(Debug, thiserror::Error)]
pub enum CheckoutError {
    #[error("confirmation action is unavailable or does not match the request")]
    InvalidAction,
    #[error("confirmation expired")]
    Expired,
    #[error("insufficient stock")]
    OutOfStock,
    #[error("reservation lifetime must be positive")]
    InvalidHoldDuration,
    #[error(transparent)]
    Cart(#[from] CartError),
    #[error(transparent)]
    Quote(#[from] QuoteError),
    #[error("checkout database operation failed")]
    Database(#[from] sqlx::Error),
}

#[derive(FromRow)]
struct Action {
    id: Uuid,
    cart_id: Uuid,
    expires_at: DateTime<Utc>,
}

/// Issue an opaque reference for a confirmation button on the current quote.
/// Only the hash is saved. Issuing a button does not create consent or reserve stock.
pub async fn issue_checkout_action(
    pool: &PgPool,
    principal: &Principal<'_>,
    quote_id: Uuid,
    quote_version: i64,
    method: PaymentMethod,
) -> Result<Uuid, CheckoutError> {
    let (session_id, owner_id, channel) =
        cart_scope(principal).ok_or(CheckoutError::InvalidAction)?;
    let mut transaction = pool.begin().await?;
    let cart_id = sqlx::query_scalar(
        "SELECT q.cart_id FROM quotes q JOIN carts c ON c.id = q.cart_id
         WHERE q.id = $1 AND c.session_id = $2 AND q.owner_id = $3 AND q.channel = $4",
    )
    .bind(quote_id)
    .bind(session_id)
    .bind(owner_id)
    .bind(channel)
    .fetch_optional(&mut *transaction)
    .await?
    .ok_or(CheckoutError::InvalidAction)?;
    lock_cart(&mut transaction, principal, cart_id).await?;
    let quote = fresh_quote(&mut transaction, principal, quote_id, None).await?;
    let method = method.as_str();
    if quote.version != quote_version || !quote.methods.iter().any(|value| value == method) {
        return Err(CheckoutError::InvalidAction);
    }

    let now = session_time(&mut transaction, session_id).await?;
    require_before_deadline(now, quote.expires_at)?;
    let action_ref = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO confirmation_actions (
            action_hash, session_id, owner_id, channel, quote_id, quote_version,
            cart_id, cart_version, method, purpose, generation, created_at, expires_at
         )
         SELECT sha256(uuid_send($1)), $2, owner_id, channel, id, version,
                cart_id, cart_version, $3, 'CHECKOUT', 1, $4, expires_at
         FROM quotes WHERE id = $5",
    )
    .bind(action_ref)
    .bind(session_id)
    .bind(method)
    .bind(now)
    .bind(quote_id)
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await?;
    Ok(action_ref)
}

/// Confirm an authenticated button request. The hold lifetime is server configuration.
pub async fn confirm_checkout(
    pool: &PgPool,
    principal: &Principal<'_>,
    request: ConfirmCheckout,
    hold_minutes: i32,
) -> Result<CheckoutResult, CheckoutError> {
    let (session_id, owner_id, channel) =
        cart_scope(principal).ok_or(CheckoutError::InvalidAction)?;
    let mut transaction = pool.begin().await?;

    let action: Action = sqlx::query_as(
        "SELECT id, cart_id, expires_at FROM confirmation_actions
         WHERE action_hash = sha256(uuid_send($1)) AND session_id = $2 AND owner_id = $3
           AND channel = $4 AND quote_id = $5 AND quote_version = $6 AND method = $7
           AND purpose = 'CHECKOUT' AND generation = 1",
    )
    .bind(request.action_ref)
    .bind(session_id)
    .bind(owner_id)
    .bind(channel)
    .bind(request.quote_id)
    .bind(request.quote_version)
    .bind(request.method.as_str())
    .fetch_optional(&mut *transaction)
    .await?
    .ok_or(CheckoutError::InvalidAction)?;

    lock_cart(&mut transaction, principal, action.cart_id).await?;
    sqlx::query_scalar::<_, Uuid>("SELECT id FROM quotes WHERE id = $1 FOR UPDATE")
        .bind(request.quote_id)
        .fetch_one(&mut *transaction)
        .await?;

    session_time(&mut transaction, session_id).await?;
    if let Some(result) = checkout_result(&mut transaction, action.id).await? {
        transaction.commit().await?;
        return Ok(result);
    }
    if hold_minutes <= 0 {
        return Err(CheckoutError::InvalidHoldDuration);
    }

    lock_checkout_inputs(&mut transaction, request.quote_id).await?;
    lock_quote_inventory(&mut transaction, request.quote_id).await?;
    let confirmed_at = session_time(&mut transaction, session_id).await?;
    require_before_deadline(confirmed_at, action.expires_at)?;
    let quote = fresh_quote(
        &mut transaction,
        principal,
        request.quote_id,
        Some(confirmed_at),
    )
    .await?;

    let order_id: Uuid = sqlx::query_scalar(
        "INSERT INTO orders (
             quote_id, quote_version, cart_id, cart_version, owner_id, channel, amount_minor, currency
         )
         SELECT id, version, cart_id, cart_version, owner_id, channel, amount_minor, currency
         FROM quotes WHERE id = $1 RETURNING id",
    )
    .bind(quote.quote_id)
    .fetch_one(&mut *transaction)
    .await?;
    sqlx::query(
        "INSERT INTO order_items (order_id, quote_id, variant_id, quantity, unit_price_minor)
         SELECT $1, quote_id, variant_id, quantity, unit_price_minor FROM quote_items WHERE quote_id = $2",
    )
    .bind(order_id)
    .bind(quote.quote_id)
    .execute(&mut *transaction)
    .await?;
    if !reserve_order_items(&mut transaction, order_id, confirmed_at, hold_minutes).await? {
        return Err(CheckoutError::OutOfStock);
    }

    let consent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO consents (
             action_id, order_id, session_id, owner_id, channel, quote_id, quote_version,
             generation, purpose, method, amount_minor, currency, confirmed_at, expires_at
         )
         SELECT a.id, $1, a.session_id, a.owner_id, a.channel, a.quote_id, a.quote_version,
                a.generation, a.purpose, a.method, q.amount_minor, q.currency, $2, a.expires_at
         FROM confirmation_actions a JOIN quotes q ON q.id = a.quote_id
         WHERE a.id = $3 RETURNING id",
    )
    .bind(order_id)
    .bind(confirmed_at)
    .bind(action.id)
    .fetch_one(&mut *transaction)
    .await?;

    queue_payment(&mut transaction, order_id, consent_id, 1, request.method).await?;

    let result = checkout_result(&mut transaction, action.id)
        .await?
        .ok_or(sqlx::Error::RowNotFound)?;
    transaction.commit().await?;
    Ok(result)
}

pub(crate) async fn queue_payment(
    connection: &mut PgConnection,
    order_id: Uuid,
    consent_id: Uuid,
    generation: i64,
    method: PaymentMethod,
) -> Result<(), sqlx::Error> {
    let intent_id = Uuid::new_v4();
    let (mode, provider, job_kind) = if method.is_stripe() {
        ("stripe_test", "stripe", "create_stripe_checkout")
    } else {
        ("mock", "mock_provider", "create_payment")
    };
    sqlx::query(
        "INSERT INTO payment_intents (id, consent_id, order_id, generation, method, mode, merchant_ref)
         VALUES ($1, $2, $3, $4, $5, $6, $1::text)",
    )
    .bind(intent_id)
    .bind(consent_id)
    .bind(order_id)
    .bind(generation)
    .bind(method.as_str())
    .bind(mode)
    .execute(&mut *connection)
    .await?;
    sqlx::query(
        "INSERT INTO payment_attempts (intent_id, order_id, provider, mode)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(intent_id)
    .bind(order_id)
    .bind(provider)
    .bind(mode)
    .execute(&mut *connection)
    .await?;
    sqlx::query(
        "INSERT INTO outbox_jobs (kind, business_key, payload)
         VALUES ($2, $1::uuid::text, jsonb_build_object('intent_id', $1::uuid))",
    )
    .bind(intent_id)
    .bind(job_kind)
    .execute(connection)
    .await?;

    Ok(())
}

async fn checkout_result(
    connection: &mut PgConnection,
    action_id: Uuid,
) -> Result<Option<CheckoutResult>, sqlx::Error> {
    sqlx::query_as(
        "SELECT o.id AS order_id, o.status, o.amount_minor, o.currency,
                i.id AS payment_intent_id, i.idempotency_key
         FROM consents c JOIN orders o ON o.id = c.order_id
         JOIN payment_intents i ON i.consent_id = c.id
         WHERE c.action_id = $1",
    )
    .bind(action_id)
    .fetch_optional(connection)
    .await
}

async fn lock_checkout_inputs(
    connection: &mut PgConnection,
    quote_id: Uuid,
) -> Result<(), sqlx::Error> {
    // Share the lock with other checkouts while excluding publication of a new rule version.
    sqlx::query("LOCK TABLE pricing_rules IN SHARE MODE")
        .execute(&mut *connection)
        .await?;
    sqlx::query(
        "SELECT a.id FROM quotes q JOIN addresses a ON a.id = q.address_ref
         WHERE q.id = $1 FOR SHARE OF a",
    )
    .bind(quote_id)
    .execute(&mut *connection)
    .await?;
    sqlx::query(
        "SELECT v.id FROM quote_items qi JOIN variants v ON v.id = qi.variant_id
         WHERE qi.quote_id = $1 ORDER BY v.id FOR SHARE OF v",
    )
    .bind(quote_id)
    .execute(connection)
    .await?;
    Ok(())
}

async fn session_time(
    connection: &mut PgConnection,
    session_id: Uuid,
) -> Result<DateTime<Utc>, CheckoutError> {
    sqlx::query_scalar(
        "WITH instant AS MATERIALIZED (SELECT clock_timestamp() AS now)
         SELECT now FROM instant, sessions WHERE id = $1 AND now < expires_at",
    )
    .bind(session_id)
    .fetch_optional(connection)
    .await?
    .ok_or(CheckoutError::InvalidAction)
}

fn require_before_deadline(
    now: DateTime<Utc>,
    expires_at: DateTime<Utc>,
) -> Result<(), CheckoutError> {
    if now >= expires_at {
        return Err(CheckoutError::Expired);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_confirmation_is_rejected_at_the_exact_deadline() {
        let deadline = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        assert!(
            require_before_deadline(deadline - chrono::Duration::microseconds(1), deadline).is_ok()
        );
        assert!(matches!(
            require_before_deadline(deadline, deadline),
            Err(CheckoutError::Expired)
        ));
    }
}
