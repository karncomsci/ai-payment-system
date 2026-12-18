//! Shared catalog and session-scoped cart operations.

use sqlx::{FromRow, PgConnection, PgPool};
use uuid::Uuid;

use crate::identity::{Channel, Principal};

#[derive(Debug, Clone, FromRow)]
pub struct ProductSummary {
    pub variant_id: Uuid,
    pub product_id: Uuid,
    pub sku: String,
    pub name_th: String,
    pub name_en: String,
    pub size: String,
    pub color_th: String,
    pub color_en: String,
    pub unit_price_minor: i64,
    pub available: i32,
}

#[derive(Debug, FromRow)]
pub struct CartItem {
    pub variant_id: Uuid,
    pub sku: String,
    pub name_th: String,
    pub size: String,
    pub unit_price_minor: i64,
    pub quantity: i32,
}

#[derive(Debug, FromRow)]
pub struct Cart {
    #[sqlx(rename = "id")]
    pub cart_id: Uuid,
    pub owner_id: Uuid,
    pub channel: String,
    pub version: i64,
    #[sqlx(skip)]
    pub items: Vec<CartItem>,
}

#[derive(Debug, thiserror::Error)]
pub enum CartError {
    #[error("cart not found")]
    NotFound,
    #[error("cart has changed")]
    VersionConflict,
    #[error("cart has already been checked out")]
    Closed,
    #[error("quantity cannot be negative")]
    InvalidQuantity,
    #[error("variant not found")]
    VariantNotFound,
    #[error("insufficient stock")]
    OutOfStock,
    #[error("cart database operation failed")]
    Database(#[from] sqlx::Error),
}

const CATALOG: &str = "
    SELECT v.id AS variant_id, v.product_id, v.sku, p.name_th, p.name_en,
           v.size, v.color_th, v.color_en, v.unit_price_minor,
           COALESCE(i.available, 0) AS available
    FROM variants v
    JOIN products p ON p.id = v.product_id
    LEFT JOIN inventory i ON i.variant_id = v.id";

pub async fn search_products(
    pool: &PgPool,
    query: &str,
) -> Result<Vec<ProductSummary>, sqlx::Error> {
    let mut sql = sqlx::QueryBuilder::new(CATALOG);
    let normalized = query
        .to_lowercase()
        .replace("และ", ",")
        .replace(" and ", ",");
    let mut first_clause = true;
    for clause in normalized.split([',', ';', '、', '\n']) {
        let mut words = clause.replace("สี", " ").replace("ไซซ์", " ");
        for color in ["ดำ", "งาช้าง", "เขียวมอส", "กรมท่า", "เทาหิน", "อิฐ", "ไวน์"]
        {
            words = words.replace(color, &format!(" {color} "));
        }
        let tokens: Vec<&str> = words
            .split_whitespace()
            .filter(|token| {
                matches!(*token, "xs" | "s" | "m" | "l" | "xl" | "xxl")
                    || token.chars().count() >= 2
            })
            .collect();
        if tokens.is_empty() {
            continue;
        }
        sql.push(if first_clause { " WHERE (" } else { " OR (" });
        first_clause = false;
        for (index, token) in tokens.into_iter().enumerate() {
            if index > 0 {
                sql.push(" AND ");
            }
            let is_size = matches!(token, "xs" | "s" | "m" | "l" | "xl" | "xxl");
            if is_size {
                sql.push("lower(v.size) = ");
            } else {
                sql.push("strpos(lower(concat_ws(' ', p.name_th, p.name_en, v.color_th, v.color_en, v.sku, p.category)), ");
            }
            sql.push_bind(token.to_owned());
            if !is_size {
                sql.push(") > 0");
            }
        }
        sql.push(")");
    }
    if first_clause && !query.trim().is_empty() {
        return Ok(Vec::new());
    }
    sql.push(" ORDER BY p.name_en, v.sku");
    sql.build_query_as().fetch_all(pool).await
}

pub async fn get_variant(
    pool: &PgPool,
    variant_id: Uuid,
) -> Result<Option<ProductSummary>, sqlx::Error> {
    sqlx::query_as(&format!("{CATALOG} WHERE v.id = $1"))
        .bind(variant_id)
        .fetch_optional(pool)
        .await
}

pub(crate) fn cart_scope(principal: &Principal<'_>) -> Option<(Uuid, Uuid, &'static str)> {
    let scope = principal.active_scope(std::time::SystemTime::now())?;
    let channel = match scope.channel {
        Channel::Web => "WEB",
        Channel::Line => "LINE",
    };
    Some((
        Uuid::parse_str(scope.session_id).ok()?,
        Uuid::parse_str(scope.owner_id).ok()?,
        channel,
    ))
}

// Serialize reads and writes of one cart, including quote issuance.
pub(crate) async fn lock_cart(
    connection: &mut PgConnection,
    principal: &Principal<'_>,
    cart_id: Uuid,
) -> Result<Cart, CartError> {
    let (session_id, owner_id, channel) = cart_scope(principal).ok_or(CartError::NotFound)?;
    sqlx::query_as(
        "SELECT id, owner_id, channel, version FROM carts
         WHERE id = $1 AND session_id = $2 AND owner_id = $3 AND channel = $4
         FOR UPDATE",
    )
    .bind(cart_id)
    .bind(session_id)
    .bind(owner_id)
    .bind(channel)
    .fetch_optional(connection)
    .await?
    .ok_or(CartError::NotFound)
}

pub(crate) async fn ensure_open(
    connection: &mut PgConnection,
    cart: &Cart,
) -> Result<(), CartError> {
    let closed: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM orders WHERE cart_id = $1 AND cart_version = $2)",
    )
    .bind(cart.cart_id)
    .bind(cart.version)
    .fetch_one(connection)
    .await?;
    if closed {
        return Err(CartError::Closed);
    }
    Ok(())
}

pub async fn get_cart(
    pool: &PgPool,
    principal: &Principal<'_>,
    cart_id: Uuid,
) -> Result<Cart, CartError> {
    let mut transaction = pool.begin().await?;
    let mut cart = lock_cart(&mut transaction, principal, cart_id).await?;
    cart.items = sqlx::query_as(
        "SELECT v.id AS variant_id, v.sku, p.name_th, v.size, v.unit_price_minor, ci.quantity
         FROM cart_items ci
         JOIN variants v ON v.id = ci.variant_id
         JOIN products p ON p.id = v.product_id
         WHERE ci.cart_id = $1
         ORDER BY v.sku",
    )
    .bind(cart_id)
    .fetch_all(&mut *transaction)
    .await?;
    transaction.commit().await?;
    Ok(cart)
}

/// Set an absolute quantity, or remove the item by setting it to zero.
/// Availability is advisory here. Checkout must reserve stock separately.
pub async fn update_cart_item(
    pool: &PgPool,
    principal: &Principal<'_>,
    cart_id: Uuid,
    variant_id: Uuid,
    quantity: i32,
    expected_version: i64,
) -> Result<i64, CartError> {
    let mut transaction = pool.begin().await?;
    let cart = lock_cart(&mut transaction, principal, cart_id).await?;
    if cart.version != expected_version {
        return Err(CartError::VersionConflict);
    }
    ensure_open(&mut transaction, &cart).await?;

    if quantity < 0 {
        return Err(CartError::InvalidQuantity);
    }
    if quantity == 0 {
        sqlx::query("DELETE FROM cart_items WHERE cart_id = $1 AND variant_id = $2")
            .bind(cart_id)
            .bind(variant_id)
            .execute(&mut *transaction)
            .await?;
    } else {
        let available: i32 = sqlx::query_scalar(
            "SELECT COALESCE(i.available, 0) FROM variants v
             LEFT JOIN inventory i ON i.variant_id = v.id WHERE v.id = $1",
        )
        .bind(variant_id)
        .fetch_optional(&mut *transaction)
        .await?
        .ok_or(CartError::VariantNotFound)?;
        if quantity > available {
            return Err(CartError::OutOfStock);
        }
        sqlx::query(
            "INSERT INTO cart_items (cart_id, variant_id, quantity) VALUES ($1, $2, $3)
             ON CONFLICT (cart_id, variant_id) DO UPDATE
             SET quantity = EXCLUDED.quantity, updated_at = statement_timestamp()",
        )
        .bind(cart_id)
        .bind(variant_id)
        .bind(quantity)
        .execute(&mut *transaction)
        .await?;
    }

    let version = sqlx::query_scalar(
        "UPDATE carts SET version = version + 1, updated_at = statement_timestamp()
         WHERE id = $1 RETURNING version",
    )
    .bind(cart_id)
    .fetch_one(&mut *transaction)
    .await?;
    transaction.commit().await?;
    Ok(version)
}
