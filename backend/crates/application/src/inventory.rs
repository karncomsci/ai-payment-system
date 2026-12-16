use chrono::{DateTime, Utc};
use sqlx::PgConnection;
use uuid::Uuid;

/// Take inventory locks in variant order before checking the final confirmation time.
pub(crate) async fn lock_quote_inventory(
    connection: &mut PgConnection,
    quote_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "SELECT i.variant_id FROM quote_items qi JOIN inventory i ON i.variant_id = qi.variant_id
         WHERE qi.quote_id = $1 ORDER BY i.variant_id FOR UPDATE OF i",
    )
    .bind(quote_id)
    .execute(connection)
    .await?;
    Ok(())
}

/// Return false when any order line cannot be reserved. The caller rolls back the transaction.
pub(crate) async fn reserve_order_items(
    connection: &mut PgConnection,
    order_id: Uuid,
    confirmed_at: DateTime<Utc>,
    hold_minutes: i32,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "WITH moved AS (
             UPDATE inventory i SET available = i.available - oi.quantity,
                 reserved = i.reserved + oi.quantity, updated_at = $2
             FROM order_items oi WHERE oi.order_id = $1 AND oi.variant_id = i.variant_id
                 AND i.available >= oi.quantity
             RETURNING i.variant_id, oi.quantity
         ), held AS (
             INSERT INTO inventory_reservations (order_id, variant_id, qty, original_deadline, hold_until)
             SELECT $1, variant_id, quantity, $2 + make_interval(mins => $3), $2 + make_interval(mins => $3)
             FROM moved RETURNING variant_id
         )
         SELECT count(*) > 0 AND count(*) = (SELECT count(*) FROM order_items WHERE order_id = $1)
         FROM held",
    )
    .bind(order_id)
    .bind(confirmed_at)
    .bind(hold_minutes)
    .fetch_one(connection)
    .await
}
