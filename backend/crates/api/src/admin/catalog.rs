use axum::{
    Router,
    extract::{Path, State},
    response::Response,
    routing::{get, put},
};
use bytes::Bytes;
use http::{HeaderMap, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgConnection;

use super::{authenticate, authenticate_mutation, record_audit};
use crate::{
    session::{ApiError, AppState, json_response},
    web::{parse_json, parse_uuid},
};

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/admin/catalog", get(catalog))
        .route("/api/v1/admin/catalog/variants/{id}", put(update_variant))
        .route("/api/v1/admin/catalog/products/{id}", put(update_product))
        .route("/api/v1/admin/pricing", put(update_pricing))
}

async fn catalog(State(state): State<AppState>, headers: HeaderMap) -> Result<Response, ApiError> {
    let mut tx = state.pool.begin().await.map_err(|_| ApiError::internal())?;
    authenticate(&state, &headers, &mut tx)
        .await?
        .require_role("CATALOG")?;
    let data: Value = sqlx::query_scalar(
        "WITH current_rule AS (SELECT max(version) AS version FROM pricing_rules)
         SELECT jsonb_build_object(
             'products', coalesce((
                 SELECT jsonb_agg(to_jsonb(p) ORDER BY p.slug)
                 FROM (SELECT id, slug, name_th, name_en, category FROM products) p
             ), '[]'),
             'variants', coalesce((
                 SELECT jsonb_agg(to_jsonb(v) ORDER BY v.sku)
                 FROM (SELECT v.id, v.product_id, v.sku, v.unit_price_minor,
                              i.available, i.reserved, i.sold
                       FROM variants v JOIN inventory i ON i.variant_id = v.id) v
             ), '[]'),
             'version', r.version,
             'shipping', coalesce((
                 SELECT jsonb_agg(to_jsonb(s) - 'rule_version' - 'created_at'
                                  ORDER BY s.shipping_option, s.service_area)
                 FROM shipping_rules s WHERE s.rule_version = r.version
             ), '[]'),
             'promotions', coalesce((
                 SELECT jsonb_agg(to_jsonb(p) - 'id' - 'rule_version' - 'created_at' ORDER BY p.code)
                 FROM promotions p WHERE p.rule_version = r.version
             ), '[]')
         ) FROM current_rule r",
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(|_| ApiError::internal())?;
    tx.commit().await.map_err(|_| ApiError::internal())?;
    Ok(json_response(StatusCode::OK, &data, None))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProductUpdate {
    name_th: String,
    name_en: String,
    category: String,
}

fn valid_label(value: &str, max_length: usize) -> bool {
    !value.trim().is_empty()
        && !value.chars().any(char::is_control)
        && value.chars().count() <= max_length
}

async fn update_product(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let mut tx = state.pool.begin().await.map_err(|_| ApiError::internal())?;
    let admin = authenticate_mutation(&state, &headers, &mut tx).await?;
    admin.require_role("CATALOG")?;
    let id = parse_uuid(&id, "id")?;
    let product: ProductUpdate = parse_json(&body)?;
    if !valid_label(&product.name_th, 120)
        || !valid_label(&product.name_en, 120)
        || !matches!(product.category.as_str(), "tops" | "layers" | "bottoms")
    {
        return Err(ApiError::bad_request("Invalid product details"));
    }
    let updated = sqlx::query(
        "UPDATE products SET name_th = $2, name_en = $3, category = $4,
                             updated_at = statement_timestamp() WHERE id = $1",
    )
    .bind(id)
    .bind(product.name_th.trim())
    .bind(product.name_en.trim())
    .bind(product.category)
    .execute(&mut *tx)
    .await
    .map_err(|_| ApiError::internal())?;
    if updated.rows_affected() == 0 {
        return Err(ApiError::not_found("Product not found"));
    }
    record_audit(&mut tx, &admin, "product.update", id).await?;
    tx.commit().await.map_err(|_| ApiError::internal())?;
    Ok(json_response(StatusCode::OK, &json!({}), None))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VariantUpdate {
    unit_price_minor: i64,
    expected_unit_price_minor: i64,
    available: i32,
    expected_available: i32,
}

fn conflict() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "STALE_ADMIN_EDIT",
        "This record changed. Reload before editing.",
        false,
    )
}

// Keep inputs within the exact integer range of the storefront JSON client.
fn valid_amount(amount: i64) -> bool {
    (0..=9_007_199_254_740_991).contains(&amount)
}

async fn update_variant(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let mut tx = state.pool.begin().await.map_err(|_| ApiError::internal())?;
    let admin = authenticate_mutation(&state, &headers, &mut tx).await?;
    admin.require_role("CATALOG")?;
    let id = parse_uuid(&id, "id")?;
    let variant: VariantUpdate = parse_json(&body)?;
    if !valid_amount(variant.unit_price_minor) || variant.available < 0 {
        return Err(ApiError::bad_request("Invalid price or stock"));
    }
    // Checkout also locks variant before inventory. Comparing stale quantities prevents
    // overwriting stock movements that committed after the operator opened the form.
    let price = sqlx::query_scalar::<_, i64>(
        "SELECT unit_price_minor FROM variants WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|_| ApiError::internal())?
    .ok_or_else(|| ApiError::not_found("Variant not found"))?;
    if price != variant.expected_unit_price_minor {
        return Err(conflict());
    }
    let stock = sqlx::query(
        "UPDATE inventory SET available = $2, updated_at = statement_timestamp()
         WHERE variant_id = $1 AND available = $3
           AND CAST($2::integer AS bigint) + reserved + sold <= 2147483647",
    )
    .bind(id)
    .bind(variant.available)
    .bind(variant.expected_available)
    .execute(&mut *tx)
    .await
    .map_err(|_| ApiError::internal())?;
    if stock.rows_affected() == 0 {
        return Err(conflict());
    }
    sqlx::query(
        "UPDATE variants SET unit_price_minor = $2, updated_at = statement_timestamp() WHERE id = $1",
    )
    .bind(id)
    .bind(variant.unit_price_minor)
    .execute(&mut *tx)
    .await
    .map_err(|_| ApiError::internal())?;
    record_audit(&mut tx, &admin, "variant.update", id).await?;
    tx.commit().await.map_err(|_| ApiError::internal())?;
    Ok(json_response(StatusCode::OK, &json!({}), None))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PricingUpdate {
    version: i64,
    change: RuleChange,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum RuleChange {
    Shipping {
        shipping_option: String,
        service_area: String,
        fee_minor: i64,
    },
    Promotion {
        code: String,
        coupon: Option<String>,
        minimum_quantity: i32,
        fixed_minor: Option<i64>,
        percentage_basis_points: Option<i32>,
        maximum_discount_minor: Option<i64>,
    },
}

async fn update_pricing(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let mut tx = state.pool.begin().await.map_err(|_| ApiError::internal())?;
    let admin = authenticate_mutation(&state, &headers, &mut tx).await?;
    admin.require_role("CATALOG")?;
    let update: PricingUpdate = parse_json(&body)?;
    // Serialize rule publishing and prevent checkout from confirming against a retiring version.
    sqlx::query("LOCK TABLE pricing_rules IN SHARE ROW EXCLUSIVE MODE")
        .execute(&mut *tx)
        .await
        .map_err(|_| ApiError::internal())?;
    let current: Option<i64> = sqlx::query_scalar("SELECT max(version) FROM pricing_rules")
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| ApiError::internal())?;
    if current != Some(update.version) {
        return Err(conflict());
    }
    let next = update
        .version
        .checked_add(1)
        .ok_or_else(ApiError::internal)?;
    clone_pricing(&mut tx, update.version, next)
        .await
        .map_err(|_| ApiError::internal())?;
    let action = match update.change {
        RuleChange::Shipping {
            shipping_option,
            service_area,
            fee_minor,
        } => {
            if !valid_label(&shipping_option, 50)
                || !valid_label(&service_area, 50)
                || !valid_amount(fee_minor)
            {
                return Err(ApiError::bad_request("Invalid shipping rule"));
            }
            let result = sqlx::query(
                "UPDATE shipping_rules SET fee_minor = $4
                 WHERE rule_version = $1 AND shipping_option = $2 AND service_area = $3",
            )
            .bind(next)
            .bind(shipping_option)
            .bind(service_area)
            .bind(fee_minor)
            .execute(&mut *tx)
            .await
            .map_err(|_| ApiError::internal())?;
            if result.rows_affected() == 0 {
                return Err(ApiError::not_found("Shipping rule not found"));
            }
            "shipping.update"
        }
        RuleChange::Promotion {
            code,
            coupon,
            minimum_quantity,
            fixed_minor,
            percentage_basis_points,
            maximum_discount_minor,
        } => {
            let coupon = coupon.map(|value| value.trim().to_ascii_uppercase());
            if !valid_label(&code, 80)
                || coupon.as_ref().is_some_and(|value| !valid_label(value, 50))
                || minimum_quantity < 1
                || fixed_minor.is_some() == percentage_basis_points.is_some()
                || fixed_minor.is_some_and(|value| !valid_amount(value))
                || maximum_discount_minor.is_some_and(|value| !valid_amount(value))
                || percentage_basis_points.is_some_and(|value| !(0..=10000).contains(&value))
            {
                return Err(ApiError::bad_request("Invalid promotion rule"));
            }
            let result = sqlx::query(
                "UPDATE promotions SET coupon = $3, minimum_quantity = $4, fixed_minor = $5,
                    percentage_basis_points = $6, maximum_discount_minor = $7
                 WHERE rule_version = $1 AND code = $2",
            )
            .bind(next)
            .bind(code)
            .bind(coupon)
            .bind(minimum_quantity)
            .bind(fixed_minor)
            .bind(percentage_basis_points)
            .bind(maximum_discount_minor)
            .execute(&mut *tx)
            .await
            .map_err(|error| {
                if error
                    .as_database_error()
                    .is_some_and(|error| error.is_unique_violation())
                {
                    ApiError::bad_request("Coupon code is already in use")
                } else {
                    ApiError::internal()
                }
            })?;
            if result.rows_affected() == 0 {
                return Err(ApiError::not_found("Promotion rule not found"));
            }
            "promotion.update"
        }
    };
    record_audit(&mut tx, &admin, action, next).await?;
    tx.commit().await.map_err(|_| ApiError::internal())?;
    Ok(json_response(
        StatusCode::OK,
        &json!({ "version": next }),
        None,
    ))
}

async fn clone_pricing(
    connection: &mut PgConnection,
    current: i64,
    next: i64,
) -> Result<(), sqlx::Error> {
    for statement in [
        "INSERT INTO pricing_rules (version, tax_policy, tax_basis_points)
         SELECT $2, tax_policy, tax_basis_points FROM pricing_rules WHERE version = $1",
        "INSERT INTO shipping_rules (rule_version, shipping_option, service_area, fee_minor)
         SELECT $2, shipping_option, service_area, fee_minor FROM shipping_rules WHERE rule_version = $1",
        "INSERT INTO promotions (rule_version, code, coupon, minimum_quantity, fixed_minor,
                                percentage_basis_points, maximum_discount_minor)
         SELECT $2, code, coupon, minimum_quantity, fixed_minor, percentage_basis_points,
                maximum_discount_minor FROM promotions WHERE rule_version = $1",
        "INSERT INTO promotion_variants (promotion_id, variant_id)
         SELECT new.id, pv.variant_id FROM promotions old
         JOIN promotions new ON new.code = old.code AND new.rule_version = $2
         JOIN promotion_variants pv ON pv.promotion_id = old.id
         WHERE old.rule_version = $1",
    ] {
        sqlx::query(statement).bind(current).bind(next).execute(&mut *connection).await?;
    }
    Ok(())
}
