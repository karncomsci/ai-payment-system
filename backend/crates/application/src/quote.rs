//! Build immutable quotes using the shared pricing rules.

use chrono::{DateTime, Utc};
use domain::money::Money;
use domain::pricing::{
    Discount, PriceLine, PricingError, PricingRules, Promotion, Rate, ShippingRate, TaxPolicy,
};
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use crate::cart::{CartError, cart_scope, ensure_open, lock_cart};
use crate::identity::Principal;

#[derive(Debug, FromRow)]
pub struct QuoteItem {
    pub variant_id: Uuid,
    pub sku: String,
    pub name_th: String,
    pub size: String,
    pub quantity: i32,
    pub unit_price_minor: i64,
}

#[derive(Debug, FromRow)]
pub struct Quote {
    #[sqlx(rename = "id")]
    pub quote_id: Uuid,
    pub cart_id: Uuid,
    pub cart_version: i64,
    pub owner_id: Uuid,
    pub channel: String,
    pub version: i64,
    pub address_ref: Uuid,
    pub address_version: i64,
    pub shipping_option: String,
    pub rule_version: i64,
    pub tax_policy: String,
    pub subtotal_minor: i64,
    pub discount_minor: i64,
    pub shipping_minor: i64,
    pub tax_minor: i64,
    pub amount_minor: i64,
    pub currency: String,
    pub methods: Vec<String>,
    pub expires_at: DateTime<Utc>,
    #[sqlx(skip)]
    pub items: Vec<QuoteItem>,
}

#[derive(Debug, thiserror::Error)]
pub enum QuoteError {
    #[error(transparent)]
    Cart(#[from] CartError),
    #[error("address not found for this cart")]
    AddressNotOwned,
    #[error("no shipping rule for this destination and shipping option")]
    NoShippingRule,
    #[error("no pricing rules available")]
    NoPricingRules,
    #[error("pricing failed: {0:?}")]
    Pricing(PricingError),
    #[error("invalid quote lifetime")]
    InvalidLifetime,
    #[error("quote not found")]
    NotFound,
    #[error("quote has expired")]
    Expired,
    #[error("quote inputs have changed")]
    Invalidated,
    #[error("insufficient stock")]
    OutOfStock,
    #[error("quote database operation failed")]
    Database(#[from] sqlx::Error),
}

#[derive(FromRow)]
struct PromotionRow {
    coupon: Option<String>,
    minimum_quantity: i32,
    fixed_minor: Option<i64>,
    percentage_basis_points: Option<i32>,
    maximum_discount_minor: Option<i64>,
    eligible_variants: Vec<String>,
}

fn money(amount: i64) -> Result<Money, QuoteError> {
    Money::from_minor(amount).ok_or(QuoteError::Pricing(PricingError::Overflow))
}

fn rate(points: i32) -> Result<Rate, QuoteError> {
    u16::try_from(points)
        .ok()
        .and_then(Rate::from_basis_points)
        .ok_or(QuoteError::Pricing(PricingError::Overflow))
}

pub struct QuoteRequest<'a> {
    pub cart_id: Uuid,
    pub cart_version: i64,
    pub address_id: Uuid,
    pub shipping_option: &'a str,
    pub coupon: Option<&'a str>,
}

pub async fn create_quote(
    pool: &PgPool,
    principal: &Principal<'_>,
    request: QuoteRequest<'_>,
    ttl_minutes: i32,
) -> Result<Quote, QuoteError> {
    create_checkout_quote(pool, principal, request, ttl_minutes, false).await
}

pub async fn create_checkout_quote(
    pool: &PgPool,
    principal: &Principal<'_>,
    request: QuoteRequest<'_>,
    ttl_minutes: i32,
    stripe: bool,
) -> Result<Quote, QuoteError> {
    if ttl_minutes <= 0 {
        return Err(QuoteError::InvalidLifetime);
    }
    let mut transaction = pool.begin().await?;
    let cart = lock_cart(&mut transaction, principal, request.cart_id).await?;
    if cart.version != request.cart_version {
        return Err(CartError::VersionConflict.into());
    }
    ensure_open(&mut transaction, &cart).await?;

    let (address_version, service_area): (i64, String) = sqlx::query_as(
        "SELECT version, service_area FROM addresses
         WHERE id = $1 AND cart_id = $2 AND owner_id = $3 FOR SHARE",
    )
    .bind(request.address_id)
    .bind(cart.cart_id)
    .bind(cart.owner_id)
    .fetch_optional(&mut *transaction)
    .await?
    .ok_or(QuoteError::AddressNotOwned)?;

    let (rule_version, tax_policy, tax_points, fee): (i64, String, i32, Option<i64>) =
        sqlx::query_as(
            "SELECT r.version, r.tax_policy, r.tax_basis_points, s.fee_minor
             FROM pricing_rules r LEFT JOIN shipping_rules s ON s.rule_version = r.version
                 AND s.shipping_option = $1 AND s.service_area = $2
             ORDER BY r.version DESC LIMIT 1",
        )
        .bind(request.shipping_option)
        .bind(&service_area)
        .fetch_optional(&mut *transaction)
        .await?
        .ok_or(QuoteError::NoPricingRules)?;
    let fee = money(fee.ok_or(QuoteError::NoShippingRule)?)?;
    let tax_rate = rate(tax_points)?;
    let tax = match tax_policy.as_str() {
        "INCLUSIVE" => TaxPolicy::Inclusive(tax_rate),
        "EXCLUSIVE" => TaxPolicy::Exclusive(tax_rate),
        _ => return Err(QuoteError::NoPricingRules),
    };

    let items: Vec<(String, i32, i64, i32)> = sqlx::query_as(
        "SELECT ci.variant_id::text, ci.quantity, v.unit_price_minor, COALESCE(i.available, 0)
         FROM cart_items ci JOIN variants v ON v.id = ci.variant_id
         LEFT JOIN inventory i ON i.variant_id = ci.variant_id
         WHERE ci.cart_id = $1 ORDER BY ci.variant_id",
    )
    .bind(cart.cart_id)
    .fetch_all(&mut *transaction)
    .await?;
    let lines = items
        .iter()
        .map(|(variant, quantity, price, available)| {
            if quantity > available {
                return Err(QuoteError::OutOfStock);
            }
            Ok(PriceLine {
                variant,
                unit_price: money(*price)?,
                quantity: u32::try_from(*quantity)
                    .map_err(|_| QuoteError::Pricing(PricingError::InvalidQuantity))?,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;

    let rows: Vec<PromotionRow> = sqlx::query_as(
        "SELECT p.coupon, p.minimum_quantity, p.fixed_minor, p.percentage_basis_points,
                p.maximum_discount_minor,
                ARRAY(SELECT pv.variant_id::text FROM promotion_variants pv
                      WHERE pv.promotion_id = p.id) AS eligible_variants
         FROM promotions p WHERE p.rule_version = $1 AND p.coupon IS NOT DISTINCT FROM $2",
    )
    .bind(rule_version)
    .bind(request.coupon)
    .fetch_all(&mut *transaction)
    .await?;
    let variants: Vec<Vec<&str>> = rows
        .iter()
        .map(|row| row.eligible_variants.iter().map(String::as_str).collect())
        .collect();
    let promotions = rows
        .iter()
        .zip(&variants)
        .map(|(row, eligible_variants)| {
            let discount = match (row.fixed_minor, row.percentage_basis_points) {
                (Some(minor), None) => Discount::Fixed(money(minor)?),
                (None, Some(points)) => Discount::Percentage(rate(points)?),
                _ => return Err(QuoteError::NoPricingRules),
            };
            Ok(Promotion {
                coupon: row.coupon.as_deref(),
                eligible_variants,
                minimum_quantity: u32::try_from(row.minimum_quantity)
                    .map_err(|_| QuoteError::Pricing(PricingError::InvalidQuantity))?,
                discount,
                maximum_discount: row.maximum_discount_minor.map(money).transpose()?,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let totals = PricingRules {
        promotions: &promotions,
        shipping: ShippingRate {
            service_area: &service_area,
            fee,
        },
        tax,
    }
    .quote(&lines, &service_area, request.coupon)
    .map_err(QuoteError::Pricing)?;

    let methods = match cart.channel.as_str() {
        "LINE" => vec!["LINK"],
        "WEB" if stripe && totals.total.minor() >= 1000 => vec!["STRIPE", "STRIPE_PROMPTPAY"],
        _ => vec!["LINK", "PROMPTPAY_QR"],
    };
    let mut quote: Quote = sqlx::query_as(
        "INSERT INTO quotes (
             cart_id, cart_version, owner_id, channel, version, address_ref, address_version,
             shipping_option, rule_version, tax_policy, subtotal_minor, discount_minor,
             shipping_minor, tax_minor, amount_minor, methods, created_at, expires_at
         ) VALUES (
             $1, $2, $3, $4, (SELECT COALESCE(max(version), 0) + 1 FROM quotes WHERE cart_id = $1),
             $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15,
             statement_timestamp(), statement_timestamp() + make_interval(mins => $16)
         ) RETURNING *",
    )
    .bind(cart.cart_id)
    .bind(cart.version)
    .bind(cart.owner_id)
    .bind(&cart.channel)
    .bind(request.address_id)
    .bind(address_version)
    .bind(request.shipping_option)
    .bind(rule_version)
    .bind(tax_policy)
    .bind(totals.subtotal.minor())
    .bind(totals.discount.minor())
    .bind(totals.shipping.minor())
    .bind(totals.tax.minor())
    .bind(totals.total.minor())
    .bind(methods)
    .bind(ttl_minutes)
    .fetch_one(&mut *transaction)
    .await?;

    for (variant, quantity, unit_price, _) in &items {
        sqlx::query(
            "INSERT INTO quote_items (quote_id, variant_id, quantity, unit_price_minor)
             VALUES ($1, $2::text::uuid, $3, $4)",
        )
        .bind(quote.quote_id)
        .bind(variant)
        .bind(quantity)
        .bind(unit_price)
        .execute(&mut *transaction)
        .await?;
    }
    quote.items = quote_items(&mut transaction, quote.quote_id).await?;
    transaction.commit().await?;
    Ok(quote)
}

#[derive(FromRow)]
struct QuoteStatus {
    #[sqlx(flatten)]
    quote: Quote,
    expired: bool,
    invalidated: bool,
}

pub async fn get_quote(
    pool: &PgPool,
    principal: &Principal<'_>,
    quote_id: Uuid,
) -> Result<Quote, QuoteError> {
    let mut connection = pool.acquire().await?;
    let mut quote = fresh_quote(&mut connection, principal, quote_id, None).await?;
    quote.items = quote_items(&mut connection, quote_id).await?;
    Ok(quote)
}

pub(crate) async fn fresh_quote(
    connection: &mut sqlx::PgConnection,
    principal: &Principal<'_>,
    quote_id: Uuid,
    at: Option<DateTime<Utc>>,
) -> Result<Quote, QuoteError> {
    let (session_id, owner_id, channel) = cart_scope(principal).ok_or(QuoteError::NotFound)?;
    let status: QuoteStatus = sqlx::query_as(
        "SELECT q.*, q.expires_at <= COALESCE($5, statement_timestamp()) AS expired,
                (q.cart_version <> c.version OR q.address_version <> a.version
                 OR q.rule_version <> (SELECT max(version) FROM pricing_rules)
                 OR EXISTS (SELECT 1 FROM quotes newer WHERE newer.cart_id = q.cart_id
                            AND newer.version > q.version)
                 OR EXISTS (SELECT 1 FROM orders o WHERE o.cart_id = q.cart_id
                            AND o.cart_version = q.cart_version)
                 OR EXISTS (SELECT 1 FROM quote_items qi JOIN variants v ON v.id = qi.variant_id
                            WHERE qi.quote_id = q.id AND qi.unit_price_minor <> v.unit_price_minor))
                AS invalidated
         FROM quotes q JOIN carts c ON c.id = q.cart_id JOIN addresses a ON a.id = q.address_ref
         WHERE q.id = $1 AND c.session_id = $2 AND q.owner_id = $3 AND q.channel = $4",
    )
    .bind(quote_id)
    .bind(session_id)
    .bind(owner_id)
    .bind(channel)
    .bind(at)
    .fetch_optional(connection)
    .await?
    .ok_or(QuoteError::NotFound)?;
    if status.expired {
        return Err(QuoteError::Expired);
    }
    if status.invalidated {
        return Err(QuoteError::Invalidated);
    }

    Ok(status.quote)
}

async fn quote_items(
    connection: &mut sqlx::PgConnection,
    quote_id: Uuid,
) -> Result<Vec<QuoteItem>, sqlx::Error> {
    sqlx::query_as(
        "SELECT qi.variant_id, v.sku, p.name_th, v.size, qi.quantity, qi.unit_price_minor
         FROM quote_items qi JOIN variants v ON v.id = qi.variant_id
         JOIN products p ON p.id = v.product_id
         WHERE qi.quote_id = $1 ORDER BY v.sku",
    )
    .bind(quote_id)
    .fetch_all(connection)
    .await
}
