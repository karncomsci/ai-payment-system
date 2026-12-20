//! Website HTTP routes matching `contracts/openapi.yaml` (T028).

use std::collections::BTreeMap;

use ai_orchestrator::chat::{
    Agent, AgentId, CodexLlm, CustomerIntent, Language, LlmProvider, MockLlm, ModelInput, Proposal,
    ProviderError, Reply, Route, SubscriptionState, Turn,
};
use application::{
    cart::{Cart, CartError, get_cart, update_cart_item},
    checkout::{
        CheckoutError, ConfirmCheckout, PaymentMethod, confirm_checkout, issue_checkout_action,
    },
    quote::{QuoteError, QuoteRequest, create_checkout_quote},
};
use axum::{
    Router,
    extract::{Path, State},
    response::Response,
    routing::{get, post},
};
use bytes::Bytes;
use chrono::{DateTime, Utc};
use http::{HeaderMap, StatusCode};
use infrastructure::mock_payment::MockPaymentProvider;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::FromRow;
use uuid::Uuid;

use crate::{
    events::{append_event, append_session_event, sse_events},
    session::{
        ApiError, AppState, AuthenticatedWebSession, authenticate_web_mutation,
        authenticate_web_session, client_rate_key, issue_web_session, json_response,
        require_csrf_header, verify_origin,
    },
};

const QUOTE_TTL_MINUTES: i32 = 10;
const HOLD_MINUTES: i32 = 15;
const MAX_CHAT_LEN: usize = 2000;
const MAX_RECIPIENT_LEN: usize = 200;
const MAX_PHONE_LEN: usize = 32;
const PHONE_DIGITS: usize = 10;
const MAX_ADDRESS_LINE_LEN: usize = 500;
const MAX_POSTAL_CODE_LEN: usize = 16;
const SESSION_CREATE_CLIENT_LIMIT: usize = 60;
const SESSION_CREATE_GLOBAL_LIMIT: usize = 300;

pub fn routes(state: AppState) -> Router {
    Router::new()
        .route("/api/v1/sessions", post(start_session))
        .route("/api/v1/products", get(list_products))
        .route(
            "/api/v1/chat/messages",
            get(chat_history).post(post_chat).delete(clear_chat),
        )
        .route("/api/v1/events", get(sse_events))
        .route("/api/v1/cart", get(read_cart))
        .route("/api/v1/cart/items", post(update_cart))
        .route("/api/v1/addresses", post(save_address))
        .route("/api/v1/checkout/quote", post(request_quote))
        .route("/api/v1/checkout/confirm", post(confirm_order))
        .route("/api/v1/orders/{order_id}", get(read_order))
        .route("/api/v1/orders/{order_id}/payment", get(read_payment))
        .with_state(state)
}

pub(crate) fn parse_json<T: for<'de> Deserialize<'de>>(bytes: &Bytes) -> Result<T, ApiError> {
    serde_json::from_slice(bytes).map_err(|_| ApiError::bad_request("Invalid JSON request body"))
}

pub(crate) fn parse_uuid(raw: &str, field: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(raw).map_err(|_| ApiError::bad_request(format!("Invalid UUID for `{field}`")))
}

// ---------------------------------------------------------------------------
// POST /api/v1/sessions (`startSession`)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartSessionBody {
    #[serde(default)]
    resume: bool,
}

async fn start_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    verify_origin(&headers, &state.config.allowed_origin)?;
    let client = client_rate_key(&headers);
    state.check_rate_limit_with(
        &format!("session-create:client:{client}"),
        SESSION_CREATE_CLIENT_LIMIT,
    )?;
    state.check_rate_limit_with("session-create:global", SESSION_CREATE_GLOBAL_LIMIT)?;
    let parsed: StartSessionBody = parse_json(&body)?;
    if parsed.resume {
        match authenticate_web_session(&state, &headers).await {
            Ok(session) => {
                return Ok(json_response(
                    StatusCode::CREATED,
                    &json!({"csrf_token": session.csrf_token}),
                    None,
                ));
            }
            Err(error) if error.status == StatusCode::UNAUTHORIZED => (),
            Err(error) => return Err(error),
        }
    }
    let (csrf_token, set_cookie) = issue_web_session(&state).await?;
    Ok(json_response(
        StatusCode::CREATED,
        &json!({ "csrf_token": csrf_token }),
        Some(&set_cookie),
    ))
}

// ---------------------------------------------------------------------------
// GET /api/v1/products (`products`)
// ---------------------------------------------------------------------------

#[derive(FromRow)]
struct CatalogRow {
    product_id: Uuid,
    name_th: String,
    name_en: String,
    category: String,
    variant_id: Uuid,
    sku: String,
    image_key: String,
    color_th: String,
    color_en: String,
    size: String,
    unit_price_minor: i64,
    available: i32,
}

async fn list_products(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let _session = authenticate_web_session(&state, &headers).await?;
    let rows: Vec<CatalogRow> = sqlx::query_as(
        "SELECT p.id AS product_id, p.name_th, p.name_en, p.category, v.id AS variant_id,
                v.sku, p.slug || '-' || v.color_code AS image_key, v.color_th, v.color_en, v.size,
                v.unit_price_minor, COALESCE(i.available, 0) AS available
         FROM products p
         JOIN variants v ON v.product_id = p.id
         LEFT JOIN inventory i ON i.variant_id = v.id
         ORDER BY p.name_en, v.sku",
    )
    .fetch_all(&state.pool)
    .await
    .map_err(|_| ApiError::internal())?;

    let mut grouped: BTreeMap<(String, Uuid), Value> = BTreeMap::new();
    for row in rows {
        let entry = grouped
            .entry((row.name_en.clone(), row.product_id))
            .or_insert_with(|| {
                json!({"product_id": row.product_id, "name": row.name_th,
                "name_en": row.name_en, "category": row.category, "variants": []})
            });
        entry["variants"]
            .as_array_mut()
            .expect("catalog variants array")
            .push(json!({
                "variant_id": row.variant_id.to_string(),
                "sku": row.sku,
                "image_key": row.image_key,
                "color_th": row.color_th,
                "color_en": row.color_en,
                "size": row.size,
                "price_minor": row.unit_price_minor,
                "available": row.available,
            }));
    }

    let products: Vec<Value> = grouped.into_values().collect();

    Ok(json_response(StatusCode::OK, &Value::Array(products), None))
}

// ---------------------------------------------------------------------------
// GET /api/v1/cart (`cart`) & POST /api/v1/cart/items (`updateCart`)
// ---------------------------------------------------------------------------

async fn active_cart_id(
    state: &AppState,
    session: &AuthenticatedWebSession,
) -> Result<Uuid, ApiError> {
    // Prefer the latest open (not yet checked out) cart for this session.
    let existing: Option<Uuid> = sqlx::query_scalar(
        "SELECT c.id
         FROM carts c
         WHERE c.session_id = $1
           AND c.owner_id = $2
           AND c.channel = 'WEB'
           AND NOT EXISTS (
               SELECT 1 FROM orders o WHERE o.cart_id = c.id AND o.cart_version = c.version
           )
         ORDER BY c.created_at DESC
         LIMIT 1",
    )
    .bind(session.session_id)
    .bind(session.owner_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|_| ApiError::internal())?;

    if let Some(cart_id) = existing {
        return Ok(cart_id);
    }

    sqlx::query_scalar(
        "INSERT INTO carts (session_id, owner_id, channel)
         VALUES ($1, $2, 'WEB')
         RETURNING id",
    )
    .bind(session.session_id)
    .bind(session.owner_id)
    .fetch_one(&state.pool)
    .await
    .map_err(|_| ApiError::internal())
}

fn cart_to_json(cart: &Cart) -> Value {
    json!({
        "cart_id": cart.cart_id.to_string(),
        "version": cart.version,
        "items": cart.items.iter().map(|item| json!({
            "variant_id": item.variant_id.to_string(),
            "quantity": item.quantity,
            "unit_price_minor": item.unit_price_minor,
        })).collect::<Vec<_>>(),
    })
}

async fn read_cart(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let session = authenticate_web_session(&state, &headers).await?;
    let principal = session.principal()?;
    let cart_id = active_cart_id(&state, &session).await?;
    let cart = get_cart(&state.pool, &principal, cart_id)
        .await
        .map_err(map_cart_error)?;
    Ok(json_response(StatusCode::OK, &cart_to_json(&cart), None))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateCartRequest {
    variant_id: String,
    quantity: i32,
    expected_version: i64,
}

async fn update_cart(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let session = authenticate_web_mutation(&state, &headers).await?;
    let req: UpdateCartRequest = parse_json(&body)?;
    if req.quantity < 0 || req.expected_version < 0 {
        return Err(ApiError::bad_request(
            "quantity and expected_version must be >= 0",
        ));
    }
    let variant_id = parse_uuid(&req.variant_id, "variant_id")?;
    let principal = session.principal()?;
    let cart_id = active_cart_id(&state, &session).await?;

    let _new_version = update_cart_item(
        &state.pool,
        &principal,
        cart_id,
        variant_id,
        req.quantity,
        req.expected_version,
    )
    .await
    .map_err(map_cart_error)?;

    let cart = get_cart(&state.pool, &principal, cart_id)
        .await
        .map_err(map_cart_error)?;
    let payload = cart_to_json(&cart);
    let _ = append_session_event(
        &state.pool,
        session.session_id,
        "cart.updated",
        Some(&cart.cart_id.to_string()),
        Uuid::new_v4(),
        &payload,
    )
    .await;

    Ok(json_response(StatusCode::OK, &payload, None))
}

fn map_cart_error(err: CartError) -> ApiError {
    match err {
        CartError::NotFound => ApiError::not_found("Cart not found"),
        CartError::VersionConflict => ApiError::new(
            StatusCode::CONFLICT,
            "STALE_CART",
            "Cart version is outdated; please reload cart",
            true,
        ),
        CartError::Closed => ApiError::new(
            StatusCode::CONFLICT,
            "CART_CLOSED",
            "Cart has already been checked out",
            false,
        ),
        CartError::InvalidQuantity | CartError::VariantNotFound => {
            ApiError::bad_request(err.to_string())
        }
        CartError::OutOfStock => ApiError::new(
            StatusCode::CONFLICT,
            "OUT_OF_STOCK",
            "Insufficient stock for requested quantity",
            false,
        ),
        CartError::Database(_) => ApiError::internal(),
    }
}

// ---------------------------------------------------------------------------
// POST /api/v1/addresses (`address`)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveAddressRequest {
    cart_id: String,
    recipient: String,
    phone: String,
    address: String,
    postal_code: String,
}

struct ValidatedAddress {
    recipient: String,
    phone: String,
    address_line: String,
    postal_code: String,
}

fn normalize_phone(raw: &str) -> Result<String, ApiError> {
    let mut digits = String::with_capacity(PHONE_DIGITS);
    for ch in raw.trim().chars() {
        match ch {
            '0'..='9' => digits.push(ch),
            ' ' | '-' => {}
            _ => {
                return Err(ApiError::bad_request(
                    "Phone number must be 10 digits starting with 06, 08 or 09",
                ));
            }
        }
    }
    let bytes = digits.as_bytes();
    if bytes.len() != PHONE_DIGITS || bytes[0] != b'0' || !matches!(bytes[1], b'6' | b'8' | b'9') {
        return Err(ApiError::bad_request(
            "Phone number must be 10 digits starting with 06, 08 or 09",
        ));
    }
    Ok(digits)
}

fn validate_address_fields(req: &SaveAddressRequest) -> Result<ValidatedAddress, ApiError> {
    let recipient = req.recipient.trim();
    let phone = req.phone.trim();
    let address_line = req.address.trim();
    let postal_code = req.postal_code.trim();
    if recipient.is_empty() || phone.is_empty() || address_line.is_empty() || postal_code.is_empty()
    {
        return Err(ApiError::bad_request("All address fields are required"));
    }
    if recipient.chars().count() > MAX_RECIPIENT_LEN
        || phone.chars().count() > MAX_PHONE_LEN
        || address_line.chars().count() > MAX_ADDRESS_LINE_LEN
        || postal_code.chars().count() > MAX_POSTAL_CODE_LEN
    {
        return Err(ApiError::bad_request(
            "Address field exceeds maximum length",
        ));
    }
    Ok(ValidatedAddress {
        recipient: recipient.to_owned(),
        phone: normalize_phone(phone)?,
        address_line: address_line.to_owned(),
        postal_code: postal_code.to_owned(),
    })
}

async fn save_address(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    verify_origin(&headers, &state.config.allowed_origin)?;
    let req: SaveAddressRequest = parse_json(&body)?;
    let cart_id = parse_uuid(&req.cart_id, "cart_id")?;
    let address = validate_address_fields(&req)?;

    let owner_id = if let Some((form_session, expected_csrf)) =
        crate::line_form::authenticate_line_form_session(&state, &headers)?
    {
        require_csrf_header(&headers, &expected_csrf)?;
        if cart_id != form_session.cart_id {
            return Err(ApiError::forbidden(
                "cart_id does not match the bound LINE form session",
            ));
        }
        let current_version: Option<i64> = sqlx::query_scalar(
            "SELECT version FROM carts
             WHERE id = $1 AND owner_id = $2 AND channel = 'LINE'",
        )
        .bind(cart_id)
        .bind(form_session.owner_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(|_| ApiError::internal())?;
        match current_version {
            Some(v) if v == form_session.cart_version => form_session.owner_id,
            Some(_) => {
                return Err(ApiError::new(
                    StatusCode::CONFLICT,
                    "STALE_CART",
                    "Cart changed after LINE form grant was issued",
                    true,
                ));
            }
            None => return Err(ApiError::forbidden("LINE cart not found")),
        }
    } else {
        let session = authenticate_web_mutation(&state, &headers).await?;
        let owns_cart: bool = sqlx::query_scalar(
            "SELECT EXISTS(
                 SELECT 1 FROM carts
                 WHERE id = $1 AND session_id = $2 AND owner_id = $3 AND channel = 'WEB'
             )",
        )
        .bind(cart_id)
        .bind(session.session_id)
        .bind(session.owner_id)
        .fetch_one(&state.pool)
        .await
        .map_err(|_| ApiError::internal())?;
        if !owns_cart {
            return Err(ApiError::forbidden("Cart does not belong to this session"));
        }
        session.owner_id
    };

    let service_area = if address.postal_code.starts_with("10") {
        "bangkok"
    } else {
        "upcountry"
    };

    let address_ref: Uuid = sqlx::query_scalar(
        "INSERT INTO addresses
            (cart_id, owner_id, recipient, phone, address_line, postal_code, service_area)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         RETURNING id",
    )
    .bind(cart_id)
    .bind(owner_id)
    .bind(&address.recipient)
    .bind(&address.phone)
    .bind(&address.address_line)
    .bind(&address.postal_code)
    .bind(service_area)
    .fetch_one(&state.pool)
    .await
    .map_err(|_| ApiError::internal())?;

    Ok(json_response(
        StatusCode::CREATED,
        &json!({ "address_ref": address_ref.to_string() }),
        None,
    ))
}

// ---------------------------------------------------------------------------
// POST /api/v1/checkout/quote (`quote`)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct QuoteBody {
    cart_id: String,
    cart_version: i64,
    address_ref: String,
    shipping_option: String,
    coupon: Option<String>,
}

async fn request_quote(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let session = authenticate_web_mutation(&state, &headers).await?;
    let req: QuoteBody = parse_json(&body)?;
    if req.cart_version < 0 || req.shipping_option.trim().is_empty() {
        return Err(ApiError::bad_request("Invalid quote request"));
    }
    let cart_id = parse_uuid(&req.cart_id, "cart_id")?;
    let address_id = parse_uuid(&req.address_ref, "address_ref")?;
    let principal = session.principal()?;

    let normalized_coupon = req
        .coupon
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_uppercase());

    let quote = create_checkout_quote(
        &state.pool,
        &principal,
        QuoteRequest {
            cart_id,
            cart_version: req.cart_version,
            address_id,
            shipping_option: req.shipping_option.trim(),
            coupon: normalized_coupon.as_deref(),
        },
        QUOTE_TTL_MINUTES,
        crate::stripe_order::enabled(&state),
    )
    .await
    .map_err(map_quote_error)?;

    let mut actions = Vec::with_capacity(quote.methods.len());
    for method_str in &quote.methods {
        let method = match method_str.as_str() {
            "LINK" => PaymentMethod::Link,
            "PROMPTPAY_QR" => PaymentMethod::PromptpayQr,
            "STRIPE" => PaymentMethod::Stripe,
            "STRIPE_PROMPTPAY" => PaymentMethod::StripePromptpay,
            _ => continue,
        };
        let action_ref = issue_checkout_action(
            &state.pool,
            &principal,
            quote.quote_id,
            quote.version,
            method,
        )
        .await
        .map_err(map_checkout_error)?;
        actions.push(json!({
            "method": method_str,
            "action_ref": action_ref.to_string(),
        }));
    }

    let payload = json!({
        "quote_id": quote.quote_id.to_string(),
        "version": quote.version,
        "items": quote.items.iter().map(|i| json!({
            "variant_id": i.variant_id.to_string(),
            "quantity": i.quantity,
            "unit_price_minor": i.unit_price_minor,
        })).collect::<Vec<_>>(),
        "subtotal_minor": quote.subtotal_minor,
        "discount_minor": quote.discount_minor,
        "shipping_minor": quote.shipping_minor,
        "tax_policy": quote.tax_policy,
        "tax_minor": quote.tax_minor,
        "amount_minor": quote.amount_minor,
        "currency": quote.currency,
        "expires_at": quote.expires_at.to_rfc3339(),
        "actions": actions,
    });

    let _ = append_session_event(
        &state.pool,
        session.session_id,
        "quote.ready",
        Some(&quote.quote_id.to_string()),
        Uuid::new_v4(),
        &payload,
    )
    .await;

    Ok(json_response(StatusCode::OK, &payload, None))
}

fn map_quote_error(err: QuoteError) -> ApiError {
    match err {
        QuoteError::Cart(c) => map_cart_error(c),
        QuoteError::AddressNotOwned => ApiError::forbidden("Address does not belong to this cart"),
        QuoteError::Pricing(domain::pricing::PricingError::InvalidCoupon) => ApiError::new(
            StatusCode::BAD_REQUEST,
            "INVALID_COUPON",
            "Coupon code is invalid or does not meet minimum quantity",
            false,
        ),
        QuoteError::NoShippingRule | QuoteError::Pricing(_) | QuoteError::InvalidLifetime => {
            ApiError::bad_request(err.to_string())
        }
        QuoteError::NotFound => ApiError::not_found("Quote not found"),
        QuoteError::Expired => ApiError::new(
            StatusCode::GONE,
            "QUOTE_EXPIRED",
            "Quote has expired; please request a new quote",
            false,
        ),
        QuoteError::Invalidated => ApiError::new(
            StatusCode::CONFLICT,
            "STALE_CART",
            "Quote inputs have changed; please request a new quote",
            true,
        ),
        QuoteError::OutOfStock => ApiError::new(
            StatusCode::CONFLICT,
            "OUT_OF_STOCK",
            "Insufficient stock",
            false,
        ),
        QuoteError::NoPricingRules | QuoteError::Database(_) => ApiError::internal(),
    }
}

// ---------------------------------------------------------------------------
// POST /api/v1/checkout/confirm (`confirm`)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfirmBody {
    quote_id: String,
    quote_version: i64,
    action_ref: String,
    method: PaymentMethod,
}

async fn confirm_order(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let session = authenticate_web_mutation(&state, &headers).await?;
    let req: ConfirmBody = parse_json(&body)?;
    if req.method.is_stripe() && !crate::stripe_order::enabled(&state) {
        return Err(ApiError::not_found("Stripe order checkout is disabled"));
    }
    if req.quote_version < 0 {
        return Err(ApiError::bad_request("quote_version must be >= 0"));
    }
    let quote_id = parse_uuid(&req.quote_id, "quote_id")?;
    let action_ref = parse_uuid(&req.action_ref, "action_ref")?;
    let principal = session.principal()?;

    let result = confirm_checkout(
        &state.pool,
        &principal,
        ConfirmCheckout {
            quote_id,
            quote_version: req.quote_version,
            action_ref,
            method: req.method,
        },
        if req.method.is_stripe() {
            domain::payment::STRIPE_HOLD_MINUTES
        } else {
            HOLD_MINUTES
        },
    )
    .await
    .map_err(map_checkout_error)?;

    let order_json = load_owned_order_json(&state, &session, result.order_id).await?;
    let _ = append_session_event(
        &state.pool,
        session.session_id,
        "order.updated",
        Some(&result.order_id.to_string()),
        Uuid::new_v4(),
        &json!({
            "order_id": result.order_id.to_string(),
            "status": result.status,
            "amount_minor": result.amount_minor,
            "currency": result.currency,
            "mode": if req.method.is_stripe() { "stripe_test" } else { "mock" },
        }),
    )
    .await;

    Ok(json_response(StatusCode::OK, &order_json, None))
}

fn map_checkout_error(err: CheckoutError) -> ApiError {
    match err {
        CheckoutError::InvalidAction => {
            ApiError::forbidden("Confirmation action is invalid or does not match")
        }
        CheckoutError::Expired => ApiError::new(
            StatusCode::GONE,
            "QUOTE_EXPIRED",
            "Confirmation quote has expired",
            false,
        ),
        CheckoutError::OutOfStock => ApiError::new(
            StatusCode::CONFLICT,
            "OUT_OF_STOCK",
            "Insufficient stock to confirm order",
            false,
        ),
        CheckoutError::Cart(c) => map_cart_error(c),
        CheckoutError::Quote(q) => map_quote_error(q),
        CheckoutError::InvalidHoldDuration | CheckoutError::Database(_) => ApiError::internal(),
    }
}

// ---------------------------------------------------------------------------
// GET /api/v1/orders/{order_id} (`order`) & /payment (`payment`)
// ---------------------------------------------------------------------------

#[derive(FromRow)]
struct OrderRow {
    id: Uuid,
    status: String,
    amount_minor: i64,
    currency: String,
}

#[derive(FromRow)]
struct OrderItemRow {
    variant_id: Uuid,
    quantity: i32,
    unit_price_minor: i64,
}

pub(crate) async fn load_owned_order_json(
    state: &AppState,
    session: &AuthenticatedWebSession,
    order_id: Uuid,
) -> Result<Value, ApiError> {
    let row: Option<OrderRow> = sqlx::query_as(
        "SELECT o.id, o.status, o.amount_minor, o.currency
         FROM orders o
         JOIN carts c ON c.id = o.cart_id
         WHERE o.id = $1
           AND o.owner_id = $2
           AND o.channel = 'WEB'
           AND c.session_id = $3",
    )
    .bind(order_id)
    .bind(session.owner_id)
    .bind(session.session_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|_| ApiError::internal())?;

    let Some(order) = row else {
        return Err(ApiError::not_found("Order not found"));
    };

    let items: Vec<OrderItemRow> = sqlx::query_as(
        "SELECT variant_id, quantity, unit_price_minor
         FROM order_items
         WHERE order_id = $1
         ORDER BY variant_id",
    )
    .bind(order.id)
    .fetch_all(&state.pool)
    .await
    .map_err(|_| ApiError::internal())?;

    Ok(json!({
        "order_id": order.id.to_string(),
        "status": order.status,
        "amount_minor": order.amount_minor,
        "currency": order.currency,
        "items": items.into_iter().map(|i| json!({
            "variant_id": i.variant_id.to_string(),
            "quantity": i.quantity,
            "unit_price_minor": i.unit_price_minor,
        })).collect::<Vec<_>>(),
    }))
}

async fn read_order(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(order_id_raw): Path<String>,
) -> Result<Response, ApiError> {
    let session = authenticate_web_session(&state, &headers).await?;
    let order_id = parse_uuid(&order_id_raw, "order_id")?;
    let order = load_owned_order_json(&state, &session, order_id).await?;
    Ok(json_response(StatusCode::OK, &order, None))
}

#[derive(FromRow)]
struct PaymentRow {
    order_id: Uuid,
    payment_attempt_id: Uuid,
    method: String,
    mode: String,
    status: String,
    order_status: String,
    amount_minor: i64,
    currency: String,
    provider_ref: Option<String>,
    artifact: Option<Value>,
    expiry: Option<DateTime<Utc>>,
    verified_at: Option<DateTime<Utc>>,
    quoted_methods: Vec<String>,
}

async fn read_payment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(order_id_raw): Path<String>,
) -> Result<Response, ApiError> {
    let session = authenticate_web_session(&state, &headers).await?;
    let order_id = parse_uuid(&order_id_raw, "order_id")?;
    let payload = load_current_payment_json(&state, &session, order_id, true).await?;
    Ok(json_response(StatusCode::OK, &payload, None))
}

pub(crate) async fn load_current_payment_json(
    state: &AppState,
    session: &AuthenticatedWebSession,
    order_id: Uuid,
    reject_cancelling: bool,
) -> Result<Value, ApiError> {
    let owned: bool = sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1 FROM orders o
             JOIN carts c ON c.id = o.cart_id
             WHERE o.id = $1
               AND o.owner_id = $2
               AND o.channel = 'WEB'
               AND c.session_id = $3
         )",
    )
    .bind(order_id)
    .bind(session.owner_id)
    .bind(session.session_id)
    .fetch_one(&state.pool)
    .await
    .map_err(|_| ApiError::internal())?;
    if !owned {
        return Err(ApiError::not_found("Payment not found"));
    }

    if reject_cancelling {
        let cancelling: bool = sqlx::query_scalar(
            "SELECT EXISTS(
                 SELECT 1 FROM orders o
                 JOIN method_change_requests m
                   ON m.order_id = o.id AND m.generation = o.generation
                 WHERE o.id = $1 AND m.state = 'CANCELLING'
             )",
        )
        .bind(order_id)
        .fetch_one(&state.pool)
        .await
        .map_err(|_| ApiError::internal())?;
        if cancelling {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "CHANGE_IN_PROGRESS",
                "Payment method cancellation is still in progress",
                true,
            ));
        }
    }

    let row: Option<PaymentRow> = sqlx::query_as(
        "SELECT o.id AS order_id,
                p.id AS payment_attempt_id,
                i.method,
                p.mode,
                p.status,
                o.status AS order_status,
                o.amount_minor,
                o.currency,
                p.provider_ref,
                p.artifact,
                p.expiry,
                p.verified_at,
                q.methods AS quoted_methods
         FROM orders o
         JOIN quotes q ON q.id = o.quote_id
         JOIN carts c ON c.id = o.cart_id
         JOIN payment_intents i ON i.order_id = o.id AND i.generation = o.generation
         JOIN payment_attempts p ON p.intent_id = i.id AND p.order_id = o.id
         WHERE o.id = $1
           AND o.owner_id = $2
           AND o.channel = 'WEB'
           AND c.session_id = $3
         ORDER BY p.created_at DESC
         LIMIT 1",
    )
    .bind(order_id)
    .bind(session.owner_id)
    .bind(session.session_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|_| ApiError::internal())?;

    let Some(row) = row else {
        return Err(ApiError::not_found("Payment not found"));
    };

    let mut payload = json!({
        "order_id": row.order_id.to_string(),
        "payment_attempt_id": row.payment_attempt_id.to_string(),
        "method": row.method,
        "mode": row.mode,
        "status": row.status,
        "amount_minor": row.amount_minor,
        "currency": row.currency,
    });
    let obj = payload.as_object_mut().expect("json object");

    if let Some(exp) = row.expiry {
        obj.insert("expires_at".into(), json!(exp.to_rfc3339()));
    }
    if let Some(verified) = row.verified_at {
        obj.insert("verified_at".into(), json!(verified.to_rfc3339()));
    }
    if row.mode == "stripe_test"
        && row.status == "PENDING"
        && row.order_status == "PENDING_PAYMENT"
        && crate::stripe_order::enabled(state)
        && let Some(expiry) = row.expiry
    {
        let alternate = if row.method == "STRIPE" {
            "STRIPE_PROMPTPAY"
        } else {
            "STRIPE"
        };
        let cutoff =
            expiry - chrono::Duration::minutes(domain::payment::STRIPE_CREATION_LEAD_MINUTES);
        if cutoff > Utc::now() && row.quoted_methods.iter().any(|method| method == alternate) {
            obj.insert("switch_to".into(), json!(alternate));
            obj.insert("switch_until".into(), json!(cutoff.to_rfc3339()));
        }
    }

    // Strict OpenAPI `oneOf`: include artifact ONLY when status == PENDING, matching method,
    // and verified against the configured HTTPS checkout origin allowlist.
    if row.status == "PENDING"
        && row.order_status == "PENDING_PAYMENT"
        && row.expiry.is_some_and(|deadline| deadline > Utc::now())
        && let Some(ref artifact) = row.artifact
    {
        match row.method.as_str() {
            "LINK" => {
                if let Some(url_str) = artifact.get("checkout_url").and_then(Value::as_str)
                    && let Some(ref pref) = row.provider_ref
                    && let Ok(pref_uuid) = Uuid::parse_str(pref)
                    && let Ok(checker) =
                        MockPaymentProvider::new(state.pool.clone(), &state.config.checkout_origin)
                    && checker.owns_checkout_url(url_str, row.order_id, pref_uuid)
                {
                    obj.insert("checkout_url".into(), json!(url_str));
                }
            }
            "PROMPTPAY_QR" => {
                if let Some(qr_ref) = artifact.get("qr_ref").and_then(Value::as_str)
                    && !qr_ref.is_empty()
                {
                    obj.insert("qr_ref".into(), json!(qr_ref));
                }
            }
            _ => {}
        }
    }
    if row.status == "PENDING"
        && row.mode == "mock"
        && !obj.contains_key("checkout_url")
        && !obj.contains_key("qr_ref")
    {
        obj.insert("status".into(), json!("UNKNOWN"));
    }

    Ok(payload)
}

// ---------------------------------------------------------------------------
// GET /api/v1/chat/messages (`history`) & POST /api/v1/chat/messages (`chat`)
// ---------------------------------------------------------------------------

#[derive(FromRow)]
struct ChatRow {
    id: Uuid,
    body: String,
    role: String,
}

async fn chat_history(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let session = authenticate_web_session(&state, &headers).await?;
    let rows: Vec<ChatRow> = sqlx::query_as(
        "SELECT id, body, role
         FROM chat_messages
         WHERE session_id = $1
         ORDER BY created_at ASC, id ASC",
    )
    .bind(session.session_id)
    .fetch_all(&state.pool)
    .await
    .map_err(|_| ApiError::internal())?;

    let messages: Vec<Value> = rows
        .into_iter()
        .map(|row| {
            json!({
                "message_id": row.id.to_string(),
                "text": row.body,
                "role": row.role,
            })
        })
        .collect();

    Ok(json_response(StatusCode::OK, &Value::Array(messages), None))
}

async fn clear_chat(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let session = authenticate_web_mutation(&state, &headers).await?;
    let mut tx = state.pool.begin().await.map_err(|_| ApiError::internal())?;
    sqlx::query("SELECT id FROM sessions WHERE id = $1 FOR NO KEY UPDATE")
        .bind(session.session_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| ApiError::internal())?;
    sqlx::query("DELETE FROM chat_messages WHERE session_id = $1")
        .bind(session.session_id)
        .execute(&mut *tx)
        .await
        .map_err(|_| ApiError::internal())?;
    sqlx::query(
        "DELETE FROM session_events
         WHERE session_id = $1 AND kind IN ('message.delta', 'message.completed')",
    )
    .bind(session.session_id)
    .execute(&mut *tx)
    .await
    .map_err(|_| ApiError::internal())?;
    tx.commit().await.map_err(|_| ApiError::internal())?;
    Ok(json_response(
        StatusCode::OK,
        &json!({"cleared": true}),
        None,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PostChatBody {
    client_message_id: String,
    text: String,
    language: Option<String>,
}

async fn post_chat(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let session = authenticate_web_mutation(&state, &headers).await?;
    let req: PostChatBody = parse_json(&body)?;
    let client_msg_id = req.client_message_id.trim();
    let text = req.text.trim();
    if client_msg_id.is_empty()
        || client_msg_id.len() > 128
        || client_msg_id.starts_with("assistant:")
        || text.is_empty()
        || text.chars().count() > MAX_CHAT_LEN
        || text.len() > 4096
    {
        return Err(ApiError::bad_request("Invalid chat message"));
    }
    let language = match req.language.as_deref() {
        Some("th") => Language::Thai,
        Some("en") => Language::English,
        None if text.chars().any(|c| ('\u{0e00}'..='\u{0e7f}').contains(&c)) => Language::Thai,
        None => Language::English,
        _ => return Err(ApiError::bad_request("Invalid chat language")),
    };

    let mut tx = state.pool.begin().await.map_err(|_| ApiError::internal())?;
    let inserted: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO chat_messages (session_id, client_message_id, role, body, created_at)
         VALUES ($1, $2, 'USER', $3, clock_timestamp())
         ON CONFLICT (session_id, client_message_id) DO NOTHING
         RETURNING id",
    )
    .bind(session.session_id)
    .bind(client_msg_id)
    .bind(text)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|_| ApiError::internal())?;

    let message_id = match inserted {
        Some(id) => {
            let cart_id = active_cart_id(&state, &session).await?;
            let quote_id = sqlx::query_scalar(
                "SELECT id FROM quotes WHERE cart_id = $1 AND owner_id = $2 AND channel = 'WEB'
                 ORDER BY version DESC LIMIT 1",
            )
            .bind(cart_id)
            .bind(session.owner_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|_| ApiError::internal())?;
            let settings = crate::assistant_settings::load(&mut tx).await?;
            let mut order: Vec<_> = settings.as_ref().map_or_else(
                || vec![AgentId::Codex, AgentId::Claude, AgentId::Gemini],
                |settings| settings.agents().collect(),
            );
            let codex_bin = crate::codex_bin_path();
            let codex_model = settings
                .as_ref()
                .and_then(|settings| settings.model_for(AgentId::Codex))
                .unwrap_or("default");
            let codex = CodexLlm {
                bin: codex_bin,
                model: (codex_model != "default").then(|| codex_model.to_owned()),
            };
            let verified_codex = state.config.codex_agent_enabled;
            if verified_codex {
                order.retain(|id| *id == AgentId::Codex);
            }
            let agents: Vec<_> = order.into_iter().enumerate().map(|(index, id)| Agent {
                id,
                subscription: SubscriptionState::Ready,
                provider: if id == AgentId::Codex && verified_codex {
                    &codex as &dyn LlmProvider
                } else if index == 0 && state.config.mock_quota_exhausted {
                    &QuotaFixture as &dyn LlmProvider
                } else {
                    &MockLlm
                },
            }).collect();
            let automatic_fallback = settings.map_or(
                state.config.mock_quota_exhausted, |settings| settings.automatic_fallback,
            );
            let reply = state.chat.run_turn(
                &session.principal()?,
                Turn { cart_id, quote_id, language, message: text, intent: CustomerIntent::Conversation },
                Route { agents: &agents, automatic_fallback },
            ).await.map_err(|_| ApiError::internal())?;
            let reply_text = if matches!(reply, Reply::Handoff) {
                crate::handoff::open_ticket(&mut tx, session.session_id, "UNRESOLVED_QUESTION").await?;
                match language {
                    Language::Thai => "ส่งคำถามให้พนักงานแล้ว ตรวจคำตอบได้ในเมนูติดต่อพนักงานครับ".to_owned(),
                    Language::English => "I sent your question to staff. Check Contact staff for their response.".to_owned(),
                }
            } else {
                storefront_reply(&reply, language)
            };
            let reply_client_id = format!("assistant:{client_msg_id}");
            let reply_id: Uuid = sqlx::query_scalar(
                "INSERT INTO chat_messages (session_id, client_message_id, role, body, created_at)
                 VALUES ($1, $2, 'ASSISTANT', $3, clock_timestamp()) RETURNING id",
            )
            .bind(session.session_id)
            .bind(&reply_client_id)
            .bind(&reply_text)
            .fetch_one(&mut *tx)
            .await
            .map_err(|_| ApiError::internal())?;

            let correlation = Uuid::new_v4();
            let reply_ref = reply_id.to_string();
            // Send a partial snapshot and the full result, both sourced from the same
            // committed reply. Replaying either event never reruns the agent.
            if let Some((index, _)) = reply_text.char_indices().nth(24) {
                append_event(
                    &mut tx, session.session_id, "message.delta", Some(&reply_ref), correlation,
                    &json!({"message_id": reply_ref, "text": &reply_text[..index]}),
                ).await.map_err(|_| ApiError::internal())?;
            }
            append_event(
                &mut tx, session.session_id, "message.completed", Some(&reply_ref), correlation,
                &json!({"message_id": reply_ref, "text": reply_text, "correlation_id": correlation}),
            ).await.map_err(|_| ApiError::internal())?;

            id
        }
        None => sqlx::query_scalar(
            "SELECT id FROM chat_messages WHERE session_id = $1 AND client_message_id = $2 AND role = 'USER'",
        )
        .bind(session.session_id)
        .bind(client_msg_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| ApiError::internal())?,
    };
    tx.commit().await.map_err(|_| ApiError::internal())?;
    Ok(json_response(
        StatusCode::ACCEPTED,
        &json!({"message_id": message_id}),
        None,
    ))
}

struct QuotaFixture;

impl LlmProvider for QuotaFixture {
    fn propose<'a>(&'a self, _: ModelInput<'a>) -> Proposal<'a> {
        Box::pin(async { Err(ProviderError::QuotaExhausted) })
    }
}

fn storefront_reply(reply: &Reply, language: Language) -> String {
    let mut message = reply.message(language).to_owned();
    if let Reply::ConfirmationRequired(quote) = reply {
        use std::fmt::Write;
        let methods = quote.methods.join(", ");
        let methods = if methods.is_empty() {
            "mock".to_owned()
        } else {
            methods
        };
        match language {
            Language::Thai => {
                let _ = write!(
                    message,
                    "\nยอดชำระ {} {} · วิธีชำระที่ใช้ได้: {} · กรุณากดยืนยันหลังตรวจยอด",
                    quote.amount_minor / 100,
                    quote.currency,
                    methods
                );
            }
            Language::English => {
                let _ = write!(
                    message,
                    "\nTotal {} {} · Available payment methods: {} · Please confirm after reviewing",
                    quote.amount_minor / 100,
                    quote.currency,
                    methods
                );
            }
        }
    }
    if let Reply::Products(items) = reply {
        for item in items {
            let (name, color, in_stock) = match language {
                Language::Thai => (&item.name_th, &item.color_th, "พร้อมขาย"),
                Language::English => (&item.name_en, &item.color_en, "in stock"),
            };
            use std::fmt::Write;
            let minor = item.unit_price_minor;
            let _ = write!(
                message,
                "\n{name} {color} · {} · ฿{}.{:02} · {in_stock} {}",
                item.size,
                minor / 100,
                minor % 100,
                item.available
            );
        }
    }
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_accepts_thai_mobile_digits_and_common_separators() {
        for (raw, expected) in [
            ("0812345678", "0812345678"),
            ("081-234-5678", "0812345678"),
            (" 081 234 5678 ", "0812345678"),
            ("0912345678", "0912345678"),
            ("0612345678", "0612345678"),
        ] {
            assert_eq!(normalize_phone(raw).unwrap(), expected);
        }
    }

    #[test]
    fn phone_rejects_non_mobile_or_malformed_numbers() {
        for raw in [
            "",
            "08123",
            "08123456789",
            "0212345678",
            "0012345678",
            "08123abc",
            "+66812345678",
            "081-234-56789",
            "081234567a",
        ] {
            let error = normalize_phone(raw).unwrap_err();
            assert_eq!(error.status, StatusCode::BAD_REQUEST);
        }
    }
}
