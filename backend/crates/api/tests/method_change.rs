//! T034 — OpenAPI contract tests for Website method change (E17–E19, FR-006).
//!
//! Covers `requestChange` (POST /orders/{order_id}/method-change),
//! `changeStatus` (GET /orders/{order_id}/method-change) and
//! `confirmChange` (POST /orders/{order_id}/method-change/confirm) in both
//! directions with duplicate/concurrent confirmation, cancel failure, paid,
//! UNKNOWN, 409 during cancellation, schema strictness, CSRF and cross-session
//! isolation.

use std::{collections::BTreeSet, path::PathBuf, time::Duration};

use api::{ApiConfig, app};
use axum::{Router, body::Body};
use chrono::{DateTime, Utc};
use http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use infrastructure::mock_payment::{MockPaymentProvider, test_support::Outcome};
use serde_json::{Map, Value, json};
use sqlx::{ConnectOptions, PgPool};
use tower::ServiceExt;
use url::Url;
use uuid::Uuid;
use worker::create_payment::{
    CreatePaymentConfig, CreatePaymentOutcome, McpPaymentGateway, process_next_create_payment_job,
};

const WEB_ORIGIN: &str = "http://127.0.0.1:3100";
const CHECKOUT_ORIGIN: &str = "https://mock-shop.example.invalid";

// ---------------------------------------------------------------------------
// OpenAPI validator helpers (contracts/openapi.yaml)
// ---------------------------------------------------------------------------

fn expect_exact_keys<'a>(
    value: &'a Value,
    required: &[&str],
    optional: &[&str],
) -> Result<&'a Map<String, Value>, String> {
    let Some(obj) = value.as_object() else {
        return Err(format!("expected JSON object, got {value}"));
    };
    let allowed: BTreeSet<&str> = required.iter().chain(optional.iter()).copied().collect();
    for key in obj.keys() {
        if !allowed.contains(key.as_str()) {
            return Err(format!("unexpected additional property `{key}` in {value}"));
        }
    }
    for &req in required {
        if !obj.contains_key(req) {
            return Err(format!("missing required property `{req}` in {value}"));
        }
    }
    Ok(obj)
}

fn require_non_empty_str<'a>(obj: &'a Map<String, Value>, field: &str) -> Result<&'a str, String> {
    let Some(s) = obj.get(field).and_then(Value::as_str) else {
        return Err(format!("`{field}` must be a string"));
    };
    if s.is_empty() {
        return Err(format!("`{field}` must have minLength 1"));
    }
    Ok(s)
}

fn require_rfc3339(obj: &Map<String, Value>, field: &str) -> Result<DateTime<Utc>, String> {
    let s = require_non_empty_str(obj, field)?;
    DateTime::parse_from_rfc3339(s)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|err| format!("`{field}` must be RFC3339 date-time: {err}"))
}

fn validate_error_schema(value: &Value) -> Result<(), String> {
    let obj = expect_exact_keys(
        value,
        &["code", "message", "retryable", "correlation_id"],
        &[],
    )?;
    require_non_empty_str(obj, "code")?;
    require_non_empty_str(obj, "message")?;
    if !obj.get("retryable").is_some_and(Value::is_boolean) {
        return Err("`retryable` must be boolean".into());
    }
    require_non_empty_str(obj, "correlation_id")?;
    Ok(())
}

fn validate_action_schema(value: &Value) -> Result<(), String> {
    let obj = expect_exact_keys(value, &["method", "action_ref"], &[])?;
    let method = require_non_empty_str(obj, "method")?;
    if !matches!(method, "LINK" | "PROMPTPAY_QR") {
        return Err(format!("invalid Action.method `{method}`"));
    }
    require_non_empty_str(obj, "action_ref")?;
    Ok(())
}

/// Mirrors the OpenAPI `Change` schema (`additionalProperties: false` + if/then).
pub fn validate_change_schema(value: &Value) -> Result<(), String> {
    let obj = expect_exact_keys(value, &["state"], &["action", "expires_at"])?;
    let state = require_non_empty_str(obj, "state")?;
    if !matches!(state, "CANCELLING" | "AWAITING_CONFIRMATION" | "BLOCKED") {
        return Err(format!("invalid Change.state `{state}`"));
    }
    if state == "AWAITING_CONFIRMATION" {
        let action = obj
            .get("action")
            .ok_or_else(|| "AWAITING_CONFIRMATION requires `action`".to_string())?;
        validate_action_schema(action)?;
        require_rfc3339(obj, "expires_at")?;
    } else if obj.contains_key("action") || obj.contains_key("expires_at") {
        return Err(format!(
            "Change state {state} must not contain `action` or `expires_at`"
        ));
    }
    Ok(())
}

fn validate_payment_schema(value: &Value) -> Result<(), String> {
    let obj = expect_exact_keys(
        value,
        &[
            "order_id",
            "payment_attempt_id",
            "method",
            "mode",
            "status",
            "amount_minor",
            "currency",
        ],
        &["checkout_url", "qr_ref", "expires_at", "verified_at"],
    )?;
    require_non_empty_str(obj, "order_id")?;
    require_non_empty_str(obj, "payment_attempt_id")?;
    let method = require_non_empty_str(obj, "method")?;
    if !matches!(method, "LINK" | "PROMPTPAY_QR") {
        return Err(format!("invalid Payment.method `{method}`"));
    }
    if require_non_empty_str(obj, "mode")? != "mock" {
        return Err("Payment.mode must be `mock`".into());
    }
    let status = require_non_empty_str(obj, "status")?;
    if !matches!(
        status,
        "CREATED"
            | "PENDING"
            | "UNKNOWN"
            | "SUCCEEDED"
            | "FAILED"
            | "EXPIRED"
            | "CANCELLED"
            | "REVIEW_REQUIRED"
    ) {
        return Err(format!("invalid Payment.status `{status}`"));
    }
    let amount = obj
        .get("amount_minor")
        .and_then(Value::as_i64)
        .ok_or_else(|| "`amount_minor` must be an integer".to_string())?;
    if amount < 0 {
        return Err("`amount_minor` must be >= 0".into());
    }
    if require_non_empty_str(obj, "currency")? != "THB" {
        return Err("Payment.currency must be THB".into());
    }
    if obj.contains_key("expires_at") {
        require_rfc3339(obj, "expires_at")?;
    }
    if obj.contains_key("verified_at") {
        require_rfc3339(obj, "verified_at")?;
    }
    let has_url = obj.contains_key("checkout_url");
    let has_qr = obj.contains_key("qr_ref");
    if has_url {
        let url_str = require_non_empty_str(obj, "checkout_url")?;
        if !url_str.starts_with("https://") {
            return Err("checkout_url must be HTTPS".into());
        }
        let parsed = Url::parse(url_str).map_err(|err| format!("invalid checkout_url: {err}"))?;
        if parsed.host_str().is_none() || !url_str["https://".len()..].contains('/') {
            return Err("checkout_url must match ^https://[^/\\s]+/".into());
        }
    }
    if has_qr {
        require_non_empty_str(obj, "qr_ref")?;
    }
    match (status, method, has_url, has_qr) {
        ("PENDING", "LINK", true, false) => Ok(()),
        ("PENDING", "PROMPTPAY_QR", false, true) => Ok(()),
        (s, _, false, false) if s != "PENDING" => Ok(()),
        _ => Err(format!(
            "Payment artifact oneOf violated: status={status} method={method} url={has_url} qr={has_qr}"
        )),
    }
}

fn validate_order_schema(value: &Value) -> Result<(), String> {
    let obj = expect_exact_keys(
        value,
        &["order_id", "status", "amount_minor", "currency", "items"],
        &[],
    )?;
    require_non_empty_str(obj, "order_id")?;
    let status = require_non_empty_str(obj, "status")?;
    if !matches!(
        status,
        "PENDING_PAYMENT" | "PAID" | "CANCELLED" | "REVIEW_REQUIRED"
    ) {
        return Err(format!("invalid Order.status `{status}`"));
    }
    if !matches!(
        obj.get("amount_minor").and_then(Value::as_i64),
        Some(n) if n >= 0
    ) {
        return Err("`amount_minor` must be a non-negative integer".into());
    }
    if require_non_empty_str(obj, "currency")? != "THB" {
        return Err("Order.currency must be THB".into());
    }
    if !obj.get("items").is_some_and(Value::is_array) {
        return Err("Order.items must be an array".into());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Pure schema contract test (Change if/then)
// ---------------------------------------------------------------------------

#[test]
fn change_schema_enforces_state_conditional_fields() {
    let awaiting = json!({
        "state": "AWAITING_CONFIRMATION",
        "action": {"method": "PROMPTPAY_QR", "action_ref": "opaque-action-ref"},
        "expires_at": "2026-12-16T10:15:00Z"
    });
    assert!(validate_change_schema(&awaiting).is_ok());

    for state in ["CANCELLING", "BLOCKED"] {
        assert!(validate_change_schema(&json!({"state": state})).is_ok());
        assert!(
            validate_change_schema(&json!({
                "state": state,
                "action": {"method": "LINK", "action_ref": "ref"}
            }))
            .is_err(),
            "{state} must forbid action"
        );
        assert!(
            validate_change_schema(&json!({
                "state": state,
                "expires_at": "2026-12-16T10:15:00Z"
            }))
            .is_err(),
            "{state} must forbid expires_at"
        );
        assert!(
            validate_change_schema(&json!({
                "state": state,
                "action": {"method": "LINK", "action_ref": "ref"},
                "expires_at": "2026-12-16T10:15:00Z"
            }))
            .is_err(),
            "{state} must forbid both fields"
        );
    }

    let mut missing_action = awaiting.clone();
    missing_action.as_object_mut().unwrap().remove("action");
    assert!(validate_change_schema(&missing_action).is_err());

    let mut missing_expiry = awaiting.clone();
    missing_expiry.as_object_mut().unwrap().remove("expires_at");
    assert!(validate_change_schema(&missing_expiry).is_err());

    let mut extra = awaiting.clone();
    extra["extra"] = json!(true);
    assert!(validate_change_schema(&extra).is_err());

    let mut bad_action = awaiting.clone();
    bad_action["action"] = json!({"method": "LINK", "action_ref": ""});
    assert!(validate_change_schema(&bad_action).is_err());

    assert!(validate_change_schema(&json!({"state": "DONE"})).is_err());
    assert!(validate_change_schema(&json!({})).is_err());
}

// ---------------------------------------------------------------------------
// HTTP helpers
// ---------------------------------------------------------------------------

struct WebSession {
    cookie: String,
    csrf_token: String,
}

struct HttpReply {
    status: StatusCode,
    body: Value,
    set_cookie: Option<String>,
}

async fn seed(pool: &PgPool) {
    sqlx::raw_sql(include_str!("../../../seeds/mock.sql"))
        .execute(pool)
        .await
        .unwrap();
}

fn test_router(pool: &PgPool) -> Router {
    app(
        pool.clone(),
        ApiConfig {
            allowed_origin: WEB_ORIGIN.into(),
            checkout_origin: CHECKOUT_ORIGIN.into(),
            secure_cookies: true,
            mock_quota_exhausted: false,
            ..ApiConfig::mock_default()
        },
    )
}

async fn send(
    router: &Router,
    method: Method,
    uri: &str,
    origin: Option<&str>,
    cookie: Option<&str>,
    csrf: Option<&str>,
    json_body: Option<Value>,
) -> HttpReply {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(origin) = origin {
        builder = builder.header(header::ORIGIN, origin);
    }
    if let Some(cookie) = cookie {
        builder = builder.header(header::COOKIE, cookie);
    }
    if let Some(csrf) = csrf {
        builder = builder.header("X-CSRF-Token", csrf);
    }
    let body = if let Some(payload) = json_body {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
        Body::from(serde_json::to_vec(&payload).unwrap())
    } else {
        Body::empty()
    };
    let response = router
        .clone()
        .oneshot(builder.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let set_cookie = response
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(|v| v.trim().to_owned());
    let collected = tokio::time::timeout(Duration::from_secs(2), response.into_body().collect())
        .await
        .expect("response body within timeout")
        .unwrap()
        .to_bytes();
    let body = if collected.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&collected).unwrap_or(Value::Null)
    };
    HttpReply {
        status,
        body,
        set_cookie,
    }
}

async fn start_web_session(router: &Router) -> WebSession {
    let reply = send(
        router,
        Method::POST,
        "/api/v1/sessions",
        Some(WEB_ORIGIN),
        None,
        None,
        Some(json!({})),
    )
    .await;
    assert_eq!(reply.status, StatusCode::CREATED);
    let csrf_token = reply.body["csrf_token"].as_str().unwrap().to_owned();
    let cookie = reply.set_cookie.expect("Set-Cookie on session creation");
    WebSession { cookie, csrf_token }
}

fn db_url(pool: &PgPool) -> String {
    pool.connect_options().to_url_lossy().to_string()
}

fn mcp_server_bin() -> PathBuf {
    let mut path = std::env::current_exe().expect("current test executable");
    path.pop();
    if path.ends_with("deps") {
        path.pop();
    }
    path.push(format!("mcp-server{}", std::env::consts::EXE_SUFFIX));
    path
}

struct PendingOrder {
    order_id: Uuid,
    order_id_str: String,
    attempt_id: Uuid,
    payment_attempt_id: String,
    merchant_ref: String,
    initial_action_ref: String,
    method: String,
}

async fn process_create_job(pool: &PgPool) -> CreatePaymentOutcome {
    let gateway = McpPaymentGateway::new(
        pool.clone(),
        mcp_server_bin(),
        db_url(pool),
        CHECKOUT_ORIGIN,
    )
    .unwrap();
    process_next_create_payment_job(pool, &gateway, &CreatePaymentConfig::new(CHECKOUT_ORIGIN))
        .await
        .unwrap()
}

async fn create_pending_order(
    router: &Router,
    pool: &PgPool,
    buyer: &WebSession,
    method: &str,
) -> PendingOrder {
    let cart = send(
        router,
        Method::GET,
        "/api/v1/cart",
        None,
        Some(&buyer.cookie),
        None,
        None,
    )
    .await;
    assert_eq!(cart.status, StatusCode::OK);
    let cart_id = cart.body["cart_id"].as_str().unwrap().to_owned();
    let v1 = cart.body["version"].as_i64().unwrap();
    let variant_id: String =
        sqlx::query_scalar("SELECT id::text FROM variants WHERE sku = 'tee-black-m'")
            .fetch_one(pool)
            .await
            .unwrap();

    let add_one = send(
        router,
        Method::POST,
        "/api/v1/cart/items",
        Some(WEB_ORIGIN),
        Some(&buyer.cookie),
        Some(&buyer.csrf_token),
        Some(json!({"variant_id": variant_id, "quantity": 1, "expected_version": v1})),
    )
    .await;
    assert_eq!(add_one.status, StatusCode::OK);
    let v2 = add_one.body["version"].as_i64().unwrap();
    let set_two = send(
        router,
        Method::POST,
        "/api/v1/cart/items",
        Some(WEB_ORIGIN),
        Some(&buyer.cookie),
        Some(&buyer.csrf_token),
        Some(json!({"variant_id": variant_id, "quantity": 2, "expected_version": v2})),
    )
    .await;
    assert_eq!(set_two.status, StatusCode::OK);
    let v3 = set_two.body["version"].as_i64().unwrap();

    let address = send(
        router,
        Method::POST,
        "/api/v1/addresses",
        Some(WEB_ORIGIN),
        Some(&buyer.cookie),
        Some(&buyer.csrf_token),
        Some(json!({
            "cart_id": cart_id,
            "recipient": "สมชาย ใจดี",
            "phone": "0812345678",
            "address": "123 สุขุมวิท",
            "postal_code": "10110"
        })),
    )
    .await;
    assert_eq!(address.status, StatusCode::CREATED);
    let address_ref = address.body["address_ref"].as_str().unwrap().to_owned();

    let quote = send(
        router,
        Method::POST,
        "/api/v1/checkout/quote",
        Some(WEB_ORIGIN),
        Some(&buyer.cookie),
        Some(&buyer.csrf_token),
        Some(json!({
            "cart_id": cart_id,
            "cart_version": v3,
            "address_ref": address_ref,
            "shipping_option": "STANDARD"
        })),
    )
    .await;
    assert_eq!(quote.status, StatusCode::OK);
    assert_eq!(quote.body["amount_minor"], 21_500);
    let quote_id = quote.body["quote_id"].as_str().unwrap().to_owned();
    let quote_version = quote.body["version"].as_i64().unwrap();
    let action_ref = quote.body["actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["method"] == method)
        .expect("quote offers requested method")["action_ref"]
        .as_str()
        .unwrap()
        .to_owned();

    let confirm = send(
        router,
        Method::POST,
        "/api/v1/checkout/confirm",
        Some(WEB_ORIGIN),
        Some(&buyer.cookie),
        Some(&buyer.csrf_token),
        Some(json!({
            "quote_id": quote_id,
            "quote_version": quote_version,
            "action_ref": action_ref,
            "method": method
        })),
    )
    .await;
    assert_eq!(confirm.status, StatusCode::OK);
    validate_order_schema(&confirm.body).unwrap();
    let order_id_str = confirm.body["order_id"].as_str().unwrap().to_owned();
    let order_id = Uuid::parse_str(&order_id_str).unwrap();

    let created = process_create_job(pool).await;
    assert!(
        matches!(created, CreatePaymentOutcome::Recorded { .. }),
        "expected worker to create payment artifact, got {created:?}"
    );

    let payment = send(
        router,
        Method::GET,
        &format!("/api/v1/orders/{order_id_str}/payment"),
        None,
        Some(&buyer.cookie),
        None,
        None,
    )
    .await;
    assert_eq!(payment.status, StatusCode::OK);
    validate_payment_schema(&payment.body).unwrap();
    assert_eq!(payment.body["status"], "PENDING");
    assert_eq!(payment.body["method"], method);
    let payment_attempt_id = payment.body["payment_attempt_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let attempt_id = Uuid::parse_str(&payment_attempt_id).unwrap();
    let merchant_ref: String = sqlx::query_scalar(
        "SELECT merchant_ref FROM payment_intents WHERE order_id = $1 AND generation = 1",
    )
    .bind(order_id)
    .fetch_one(pool)
    .await
    .unwrap();

    PendingOrder {
        order_id,
        order_id_str,
        attempt_id,
        payment_attempt_id,
        merchant_ref,
        initial_action_ref: action_ref,
        method: method.to_owned(),
    }
}

async fn count(pool: &PgPool, sql: &str, order_id: Uuid) -> i64 {
    sqlx::query_scalar(sql)
        .bind(order_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn order_status(pool: &PgPool, order_id: Uuid) -> String {
    sqlx::query_scalar("SELECT status FROM orders WHERE id = $1")
        .bind(order_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn order_generation(pool: &PgPool, order_id: Uuid) -> i64 {
    sqlx::query_scalar("SELECT generation FROM orders WHERE id = $1")
        .bind(order_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

// ---------------------------------------------------------------------------
// Contract tests
// ---------------------------------------------------------------------------

#[sqlx::test(migrations = "../../migrations")]
async fn rejects_unauthorized_cross_session_and_malformed_requests(pool: PgPool) {
    seed(&pool).await;
    let router = test_router(&pool);
    let buyer_a = start_web_session(&router).await;
    let buyer_b = start_web_session(&router).await;
    let order = create_pending_order(&router, &pool, &buyer_a, "LINK").await;

    // Unauthenticated reads and mutations are rejected with OpenAPI Error.
    let unauth = send(
        &router,
        Method::GET,
        &format!("/api/v1/orders/{}/method-change", order.order_id_str),
        None,
        None,
        None,
        None,
    )
    .await;
    assert_eq!(unauth.status, StatusCode::UNAUTHORIZED);
    validate_error_schema(&unauth.body).unwrap();

    let unauth_post = send(
        &router,
        Method::POST,
        &format!("/api/v1/orders/{}/method-change", order.order_id_str),
        Some(WEB_ORIGIN),
        None,
        None,
        Some(json!({"payment_attempt_id": order.payment_attempt_id, "method": "PROMPTPAY_QR"})),
    )
    .await;
    assert_eq!(unauth_post.status, StatusCode::UNAUTHORIZED);
    validate_error_schema(&unauth_post.body).unwrap();

    // Missing Origin / CSRF are forbidden.
    let no_origin = send(
        &router,
        Method::POST,
        &format!("/api/v1/orders/{}/method-change", order.order_id_str),
        None,
        Some(&buyer_a.cookie),
        Some(&buyer_a.csrf_token),
        Some(json!({"payment_attempt_id": order.payment_attempt_id, "method": "PROMPTPAY_QR"})),
    )
    .await;
    assert_eq!(no_origin.status, StatusCode::FORBIDDEN);
    validate_error_schema(&no_origin.body).unwrap();

    let no_csrf = send(
        &router,
        Method::POST,
        &format!("/api/v1/orders/{}/method-change", order.order_id_str),
        Some(WEB_ORIGIN),
        Some(&buyer_a.cookie),
        None,
        Some(json!({"payment_attempt_id": order.payment_attempt_id, "method": "PROMPTPAY_QR"})),
    )
    .await;
    assert_eq!(no_csrf.status, StatusCode::FORBIDDEN);
    validate_error_schema(&no_csrf.body).unwrap();

    // Missing, extra, invalid or same-method fields are rejected before any state change.
    for bad_body in [
        json!({"payment_attempt_id": order.payment_attempt_id}),
        json!({"method": "PROMPTPAY_QR"}),
        json!({"payment_attempt_id": order.payment_attempt_id, "method": "PROMPTPAY_QR", "extra": 1}),
        json!({"payment_attempt_id": order.payment_attempt_id, "method": "CASH"}),
        json!({"payment_attempt_id": "not-a-uuid", "method": "PROMPTPAY_QR"}),
        json!({"payment_attempt_id": Uuid::new_v4().to_string(), "method": "PROMPTPAY_QR"}),
        json!({"payment_attempt_id": order.payment_attempt_id, "method": "LINK"}),
    ] {
        let reply = send(
            &router,
            Method::POST,
            &format!("/api/v1/orders/{}/method-change", order.order_id_str),
            Some(WEB_ORIGIN),
            Some(&buyer_a.cookie),
            Some(&buyer_a.csrf_token),
            Some(bad_body.clone()),
        )
        .await;
        assert!(
            reply.status.is_client_error(),
            "body {bad_body} must be rejected, got {} {}",
            reply.status,
            reply.body
        );
        validate_error_schema(&reply.body).unwrap();
    }
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM method_change_requests WHERE order_id = $1",
            order.order_id
        )
        .await,
        0
    );

    // Cross-session Buyer B cannot read order change status or trigger any mutation.
    let cross_get = send(
        &router,
        Method::GET,
        &format!("/api/v1/orders/{}/method-change", order.order_id_str),
        None,
        Some(&buyer_b.cookie),
        None,
        None,
    )
    .await;
    assert!(matches!(
        cross_get.status,
        StatusCode::FORBIDDEN | StatusCode::NOT_FOUND
    ));
    validate_error_schema(&cross_get.body).unwrap();

    let cross_post = send(
        &router,
        Method::POST,
        &format!("/api/v1/orders/{}/method-change", order.order_id_str),
        Some(WEB_ORIGIN),
        Some(&buyer_b.cookie),
        Some(&buyer_b.csrf_token),
        Some(json!({"payment_attempt_id": order.payment_attempt_id, "method": "PROMPTPAY_QR"})),
    )
    .await;
    assert!(matches!(
        cross_post.status,
        StatusCode::FORBIDDEN | StatusCode::NOT_FOUND
    ));
    validate_error_schema(&cross_post.body).unwrap();

    let cross_confirm = send(
        &router,
        Method::POST,
        &format!(
            "/api/v1/orders/{}/method-change/confirm",
            order.order_id_str
        ),
        Some(WEB_ORIGIN),
        Some(&buyer_b.cookie),
        Some(&buyer_b.csrf_token),
        Some(json!({"method": "PROMPTPAY_QR", "action_ref": Uuid::new_v4().to_string()})),
    )
    .await;
    assert!(matches!(
        cross_confirm.status,
        StatusCode::FORBIDDEN | StatusCode::NOT_FOUND
    ));
    validate_error_schema(&cross_confirm.body).unwrap();

    // Missing action_ref or extra properties on confirmChange are rejected.
    for bad_body in [
        json!({"method": "PROMPTPAY_QR"}),
        json!({"action_ref": Uuid::new_v4().to_string()}),
        json!({"method": "PROMPTPAY_QR", "action_ref": Uuid::new_v4().to_string(), "extra": true}),
        json!({"method": "PROMPTPAY_QR", "action_ref": "not-a-uuid"}),
    ] {
        let reply = send(
            &router,
            Method::POST,
            &format!(
                "/api/v1/orders/{}/method-change/confirm",
                order.order_id_str
            ),
            Some(WEB_ORIGIN),
            Some(&buyer_a.cookie),
            Some(&buyer_a.csrf_token),
            Some(bad_body.clone()),
        )
        .await;
        assert!(
            reply.status.is_client_error(),
            "body {bad_body} -> {}",
            reply.status
        );
        validate_error_schema(&reply.body).unwrap();
    }

    // No side effects from rejected requests.
    let (status, generation, intents, attempts, mc_state): (String, i64, i64, i64, Option<String>) =
        sqlx::query_as(
            "SELECT o.status, o.generation,
                    (SELECT count(*) FROM payment_intents WHERE order_id = o.id),
                    (SELECT count(*) FROM payment_attempts WHERE order_id = o.id),
                    (SELECT state FROM method_change_requests WHERE order_id = o.id LIMIT 1)
             FROM orders o WHERE o.id = $1",
        )
        .bind(order.order_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(status, "PENDING_PAYMENT");
    assert_eq!(generation, 1);
    assert_eq!(intents, 1);
    assert_eq!(attempts, 1);
    assert_eq!(mc_state, None);
}

#[sqlx::test(migrations = "../../migrations")]
async fn link_to_qr_switches_on_same_order_and_reservation_with_new_generation(pool: PgPool) {
    seed(&pool).await;
    let router = test_router(&pool);
    let buyer = start_web_session(&router).await;
    let order = create_pending_order(&router, &pool, &buyer, "LINK").await;
    let reservation_before: (Uuid, i32, String) = sqlx::query_as(
        "SELECT variant_id, qty, state FROM inventory_reservations WHERE order_id = $1",
    )
    .bind(order.order_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    // Request method change: synchronous mock cancellation verifies CANCELLED and issues action.
    let change_reply = send(
        &router,
        Method::POST,
        &format!("/api/v1/orders/{}/method-change", order.order_id_str),
        Some(WEB_ORIGIN),
        Some(&buyer.cookie),
        Some(&buyer.csrf_token),
        Some(json!({
            "payment_attempt_id": order.payment_attempt_id,
            "method": "PROMPTPAY_QR"
        })),
    )
    .await;
    assert_eq!(
        change_reply.status,
        StatusCode::ACCEPTED,
        "{}",
        change_reply.body
    );
    validate_change_schema(&change_reply.body).unwrap();
    assert_eq!(change_reply.body["state"], "AWAITING_CONFIRMATION");
    assert_eq!(change_reply.body["action"]["method"], "PROMPTPAY_QR");
    let action_ref = change_reply.body["action"]["action_ref"]
        .as_str()
        .unwrap()
        .to_owned();
    let change_expires =
        DateTime::parse_from_rfc3339(change_reply.body["expires_at"].as_str().unwrap())
            .unwrap()
            .with_timezone(&Utc);
    let hold_until: DateTime<Utc> =
        sqlx::query_scalar("SELECT hold_until FROM inventory_reservations WHERE order_id = $1")
            .bind(order.order_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        change_expires <= hold_until,
        "new action expiry must not exceed hold_until"
    );

    // Old attempt is CANCELLED with artifact hidden, provider cancelled, no new intent/order/stock move.
    let old_attempt: (String, Option<Value>, Option<String>) =
        sqlx::query_as("SELECT status, artifact, provider_ref FROM payment_attempts WHERE id = $1")
            .bind(order.attempt_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(old_attempt.0, "CANCELLED");
    assert_eq!(old_attempt.1, None);
    assert!(old_attempt.2.is_some());
    let provider_old: String =
        sqlx::query_scalar("SELECT status FROM mock_provider_payments WHERE merchant_ref = $1")
            .bind(&order.merchant_ref)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(provider_old, "CANCELLED");
    assert_eq!(order_generation(&pool, order.order_id).await, 1);
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM payment_intents WHERE order_id = $1",
            order.order_id
        )
        .await,
        1
    );
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM orders WHERE id = $1",
            order.order_id
        )
        .await,
        1
    );
    let reservation_after: (Uuid, i32, String) = sqlx::query_as(
        "SELECT variant_id, qty, state FROM inventory_reservations WHERE order_id = $1",
    )
    .bind(order.order_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(reservation_before, reservation_after);
    let inventory: (i32, i32, i32) =
        sqlx::query_as("SELECT available, reserved, sold FROM inventory WHERE variant_id = $1")
            .bind(reservation_before.0)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(inventory, (3, 2, 0));

    // Old artifact is never exposed after cancellation.
    let cancelled_payment = send(
        &router,
        Method::GET,
        &format!("/api/v1/orders/{}/payment", order.order_id_str),
        None,
        Some(&buyer.cookie),
        None,
        None,
    )
    .await;
    assert_eq!(cancelled_payment.status, StatusCode::OK);
    validate_payment_schema(&cancelled_payment.body).unwrap();
    assert_eq!(cancelled_payment.body["status"], "CANCELLED");
    assert!(cancelled_payment.body.get("checkout_url").is_none());

    // changeStatus returns an action bound to the other method, and no QR exists yet.
    let status_reply = send(
        &router,
        Method::GET,
        &format!("/api/v1/orders/{}/method-change", order.order_id_str),
        None,
        Some(&buyer.cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status_reply.status, StatusCode::OK);
    validate_change_schema(&status_reply.body).unwrap();
    assert_eq!(status_reply.body["state"], "AWAITING_CONFIRMATION");
    assert_eq!(status_reply.body["action"]["method"], "PROMPTPAY_QR");
    assert!(
        !status_reply.body["action"]["action_ref"]
            .as_str()
            .unwrap()
            .is_empty()
    );
    let status_expires =
        DateTime::parse_from_rfc3339(status_reply.body["expires_at"].as_str().unwrap())
            .unwrap()
            .with_timezone(&Utc);
    assert!(status_expires <= hold_until);
    let provider_count_before_confirm: i64 =
        sqlx::query_scalar("SELECT count(*) FROM mock_provider_payments WHERE order_id = $1")
            .bind(order.order_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(provider_count_before_confirm, 1);

    // Confirm the new method; replay immediately returns the same payment without new intent.
    let confirm_body = json!({"method": "PROMPTPAY_QR", "action_ref": action_ref});
    let confirm_reply = send(
        &router,
        Method::POST,
        &format!(
            "/api/v1/orders/{}/method-change/confirm",
            order.order_id_str
        ),
        Some(WEB_ORIGIN),
        Some(&buyer.cookie),
        Some(&buyer.csrf_token),
        Some(confirm_body.clone()),
    )
    .await;
    assert_eq!(
        confirm_reply.status,
        StatusCode::OK,
        "{}",
        confirm_reply.body
    );
    validate_payment_schema(&confirm_reply.body).unwrap();
    assert_eq!(confirm_reply.body["order_id"], order.order_id_str);
    assert_eq!(confirm_reply.body["method"], "PROMPTPAY_QR");
    assert_eq!(confirm_reply.body["status"], "CREATED");
    assert_eq!(confirm_reply.body["amount_minor"], 21_500);
    assert_eq!(confirm_reply.body["currency"], "THB");
    let new_attempt_id = confirm_reply.body["payment_attempt_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(new_attempt_id, order.payment_attempt_id);
    assert!(confirm_reply.body.get("qr_ref").is_none());

    let replay = send(
        &router,
        Method::POST,
        &format!(
            "/api/v1/orders/{}/method-change/confirm",
            order.order_id_str
        ),
        Some(WEB_ORIGIN),
        Some(&buyer.cookie),
        Some(&buyer.csrf_token),
        Some(confirm_body),
    )
    .await;
    assert_eq!(replay.status, StatusCode::OK);
    assert_eq!(replay.body["payment_attempt_id"], new_attempt_id);
    validate_payment_schema(&replay.body).unwrap();

    assert_eq!(order_generation(&pool, order.order_id).await, 2);
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM payment_intents WHERE order_id = $1",
            order.order_id
        )
        .await,
        2
    );
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM consents WHERE order_id = $1",
            order.order_id
        )
        .await,
        2
    );
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM payment_attempts WHERE order_id = $1",
            order.order_id
        )
        .await,
        2
    );
    let outbox_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox_jobs j
         JOIN payment_intents i ON j.business_key = i.id::text
         WHERE j.kind = 'create_payment' AND i.order_id = $1",
    )
    .bind(order.order_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(outbox_count, 2);
    let new_intent_key: (Uuid, String) = sqlx::query_as(
        "SELECT idempotency_key, method FROM payment_intents WHERE order_id = $1 AND generation = 2",
    )
    .bind(order.order_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(new_intent_key.1, "PROMPTPAY_QR");
    let old_key: Uuid = sqlx::query_scalar(
        "SELECT idempotency_key FROM payment_intents WHERE order_id = $1 AND generation = 1",
    )
    .bind(order.order_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_ne!(old_key, new_intent_key.0);

    // Old initial checkout action cannot be used to change method or create another intent.
    let stale_initial = send(
        &router,
        Method::POST,
        &format!(
            "/api/v1/orders/{}/method-change/confirm",
            order.order_id_str
        ),
        Some(WEB_ORIGIN),
        Some(&buyer.cookie),
        Some(&buyer.csrf_token),
        Some(json!({"method": "LINK", "action_ref": order.initial_action_ref})),
    )
    .await;
    assert_eq!(stale_initial.status, StatusCode::FORBIDDEN);
    validate_error_schema(&stale_initial.body).unwrap();

    // Worker creates the new QR artifact via MCP; GET payment exposes only the mock QR.
    let created = process_create_job(&pool).await;
    assert!(
        matches!(created, CreatePaymentOutcome::Recorded { .. }),
        "expected new QR creation, got {created:?}"
    );
    let qr_payment = send(
        &router,
        Method::GET,
        &format!("/api/v1/orders/{}/payment", order.order_id_str),
        None,
        Some(&buyer.cookie),
        None,
        None,
    )
    .await;
    assert_eq!(qr_payment.status, StatusCode::OK);
    validate_payment_schema(&qr_payment.body).unwrap();
    assert_eq!(qr_payment.body["status"], "PENDING");
    assert_eq!(qr_payment.body["method"], "PROMPTPAY_QR");
    assert_eq!(qr_payment.body["payment_attempt_id"], new_attempt_id);
    assert!(
        qr_payment.body["qr_ref"]
            .as_str()
            .unwrap()
            .starts_with("TEST-PROMPTPAY-")
    );
    assert!(qr_payment.body.get("checkout_url").is_none());
    assert_eq!(order_status(&pool, order.order_id).await, "PENDING_PAYMENT");
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM inventory_reservations WHERE order_id = $1",
            order.order_id
        )
        .await,
        1
    );
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM mock_provider_payments WHERE order_id = $1",
            order.order_id
        )
        .await,
        2
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn qr_to_link_and_stale_generation_action_rejected(pool: PgPool) {
    seed(&pool).await;
    let router = test_router(&pool);
    let buyer = start_web_session(&router).await;
    let order = create_pending_order(&router, &pool, &buyer, "PROMPTPAY_QR").await;
    assert_eq!(order.method, "PROMPTPAY_QR");

    // QR -> LINK
    let change = send(
        &router,
        Method::POST,
        &format!("/api/v1/orders/{}/method-change", order.order_id_str),
        Some(WEB_ORIGIN),
        Some(&buyer.cookie),
        Some(&buyer.csrf_token),
        Some(json!({"payment_attempt_id": order.payment_attempt_id, "method": "LINK"})),
    )
    .await;
    assert_eq!(change.status, StatusCode::ACCEPTED, "{}", change.body);
    validate_change_schema(&change.body).unwrap();
    assert_eq!(change.body["state"], "AWAITING_CONFIRMATION");
    assert_eq!(change.body["action"]["method"], "LINK");
    let action_gen2 = change.body["action"]["action_ref"]
        .as_str()
        .unwrap()
        .to_owned();

    let confirm_gen2 = send(
        &router,
        Method::POST,
        &format!(
            "/api/v1/orders/{}/method-change/confirm",
            order.order_id_str
        ),
        Some(WEB_ORIGIN),
        Some(&buyer.cookie),
        Some(&buyer.csrf_token),
        Some(json!({"method": "LINK", "action_ref": action_gen2})),
    )
    .await;
    assert_eq!(confirm_gen2.status, StatusCode::OK, "{}", confirm_gen2.body);
    validate_payment_schema(&confirm_gen2.body).unwrap();
    assert_eq!(confirm_gen2.body["method"], "LINK");
    let gen2_attempt = confirm_gen2.body["payment_attempt_id"]
        .as_str()
        .unwrap()
        .to_owned();

    let created = process_create_job(&pool).await;
    assert!(matches!(created, CreatePaymentOutcome::Recorded { .. }));
    let link_payment = send(
        &router,
        Method::GET,
        &format!("/api/v1/orders/{}/payment", order.order_id_str),
        None,
        Some(&buyer.cookie),
        None,
        None,
    )
    .await;
    assert_eq!(link_payment.status, StatusCode::OK);
    validate_payment_schema(&link_payment.body).unwrap();
    assert_eq!(link_payment.body["status"], "PENDING");
    assert_eq!(link_payment.body["method"], "LINK");
    assert!(link_payment.body.get("qr_ref").is_none());
    assert!(
        link_payment.body["checkout_url"]
            .as_str()
            .unwrap()
            .starts_with(CHECKOUT_ORIGIN)
    );

    // LINK -> QR again (generation 3), then the old generation 2 action is rejected.
    let change_gen3 = send(
        &router,
        Method::POST,
        &format!("/api/v1/orders/{}/method-change", order.order_id_str),
        Some(WEB_ORIGIN),
        Some(&buyer.cookie),
        Some(&buyer.csrf_token),
        Some(json!({"payment_attempt_id": gen2_attempt, "method": "PROMPTPAY_QR"})),
    )
    .await;
    assert_eq!(
        change_gen3.status,
        StatusCode::ACCEPTED,
        "{}",
        change_gen3.body
    );
    validate_change_schema(&change_gen3.body).unwrap();
    assert_eq!(change_gen3.body["action"]["method"], "PROMPTPAY_QR");
    let action_gen3 = change_gen3.body["action"]["action_ref"]
        .as_str()
        .unwrap()
        .to_owned();

    let confirm_gen3 = send(
        &router,
        Method::POST,
        &format!(
            "/api/v1/orders/{}/method-change/confirm",
            order.order_id_str
        ),
        Some(WEB_ORIGIN),
        Some(&buyer.cookie),
        Some(&buyer.csrf_token),
        Some(json!({"method": "PROMPTPAY_QR", "action_ref": action_gen3})),
    )
    .await;
    assert_eq!(confirm_gen3.status, StatusCode::OK, "{}", confirm_gen3.body);
    validate_payment_schema(&confirm_gen3.body).unwrap();
    assert_eq!(order_generation(&pool, order.order_id).await, 3);
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM payment_intents WHERE order_id = $1",
            order.order_id
        )
        .await,
        3
    );

    // Worker publishes the new QR artifact before another switch can be verified.
    let created = process_create_job(&pool).await;
    assert!(
        matches!(created, CreatePaymentOutcome::Recorded { .. }),
        "expected QR creation, got {created:?}"
    );

    // Replaying the already-superseded generation 2 action is rejected (stale generation).
    let stale_gen2 = send(
        &router,
        Method::POST,
        &format!(
            "/api/v1/orders/{}/method-change/confirm",
            order.order_id_str
        ),
        Some(WEB_ORIGIN),
        Some(&buyer.cookie),
        Some(&buyer.csrf_token),
        Some(json!({"method": "LINK", "action_ref": action_gen2})),
    )
    .await;
    assert_eq!(stale_gen2.status, StatusCode::FORBIDDEN);
    validate_error_schema(&stale_gen2.body).unwrap();

    // Wrong method for a fresh awaiting action is rejected.
    let change_gen4 = send(
        &router,
        Method::POST,
        &format!("/api/v1/orders/{}/method-change", order.order_id_str),
        Some(WEB_ORIGIN),
        Some(&buyer.cookie),
        Some(&buyer.csrf_token),
        Some(json!({
            "payment_attempt_id": confirm_gen3.body["payment_attempt_id"],
            "method": "LINK"
        })),
    )
    .await;
    assert_eq!(
        change_gen4.status,
        StatusCode::ACCEPTED,
        "{}",
        change_gen4.body
    );
    let action_gen4 = change_gen4.body["action"]["action_ref"]
        .as_str()
        .unwrap()
        .to_owned();
    let wrong_method = send(
        &router,
        Method::POST,
        &format!(
            "/api/v1/orders/{}/method-change/confirm",
            order.order_id_str
        ),
        Some(WEB_ORIGIN),
        Some(&buyer.cookie),
        Some(&buyer.csrf_token),
        Some(json!({"method": "PROMPTPAY_QR", "action_ref": action_gen4})),
    )
    .await;
    assert_eq!(wrong_method.status, StatusCode::FORBIDDEN);
    validate_error_schema(&wrong_method.body).unwrap();
    assert_eq!(order_generation(&pool, order.order_id).await, 3);
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM payment_intents WHERE order_id = $1",
            order.order_id
        )
        .await,
        3
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn concurrent_confirm_change_creates_one_new_intent_and_consent(pool: PgPool) {
    seed(&pool).await;
    let router = test_router(&pool);
    let buyer = start_web_session(&router).await;
    let order = create_pending_order(&router, &pool, &buyer, "LINK").await;

    let change = send(
        &router,
        Method::POST,
        &format!("/api/v1/orders/{}/method-change", order.order_id_str),
        Some(WEB_ORIGIN),
        Some(&buyer.cookie),
        Some(&buyer.csrf_token),
        Some(json!({"payment_attempt_id": order.payment_attempt_id, "method": "PROMPTPAY_QR"})),
    )
    .await;
    assert_eq!(change.status, StatusCode::ACCEPTED, "{}", change.body);
    assert_eq!(change.body["state"], "AWAITING_CONFIRMATION");

    // Two tabs each fetch an awaiting action via changeStatus, then confirm concurrently.
    let status_a = send(
        &router,
        Method::GET,
        &format!("/api/v1/orders/{}/method-change", order.order_id_str),
        None,
        Some(&buyer.cookie),
        None,
        None,
    )
    .await;
    let status_b = send(
        &router,
        Method::GET,
        &format!("/api/v1/orders/{}/method-change", order.order_id_str),
        None,
        Some(&buyer.cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status_a.status, StatusCode::OK);
    assert_eq!(status_b.status, StatusCode::OK);
    validate_change_schema(&status_a.body).unwrap();
    validate_change_schema(&status_b.body).unwrap();
    let action_a = status_a.body["action"]["action_ref"]
        .as_str()
        .unwrap()
        .to_owned();
    let action_b = status_b.body["action"]["action_ref"]
        .as_str()
        .unwrap()
        .to_owned();

    let path = format!(
        "/api/v1/orders/{}/method-change/confirm",
        order.order_id_str
    );
    let (reply_a, reply_b) = tokio::join!(
        send(
            &router,
            Method::POST,
            &path,
            Some(WEB_ORIGIN),
            Some(&buyer.cookie),
            Some(&buyer.csrf_token),
            Some(json!({"method": "PROMPTPAY_QR", "action_ref": action_a})),
        ),
        send(
            &router,
            Method::POST,
            &path,
            Some(WEB_ORIGIN),
            Some(&buyer.cookie),
            Some(&buyer.csrf_token),
            Some(json!({"method": "PROMPTPAY_QR", "action_ref": action_b})),
        ),
    );
    assert_eq!(reply_a.status, StatusCode::OK, "{}", reply_a.body);
    assert_eq!(reply_b.status, StatusCode::OK, "{}", reply_b.body);
    validate_payment_schema(&reply_a.body).unwrap();
    validate_payment_schema(&reply_b.body).unwrap();
    assert_eq!(
        reply_a.body["payment_attempt_id"],
        reply_b.body["payment_attempt_id"]
    );
    assert_eq!(reply_a.body["method"], "PROMPTPAY_QR");
    assert_eq!(reply_b.body["method"], "PROMPTPAY_QR");

    assert_eq!(order_generation(&pool, order.order_id).await, 2);
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM payment_intents WHERE order_id = $1",
            order.order_id
        )
        .await,
        2
    );
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM consents WHERE order_id = $1",
            order.order_id
        )
        .await,
        2
    );
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM payment_attempts WHERE order_id = $1",
            order.order_id
        )
        .await,
        2
    );
    let active_attempts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM payment_attempts
         WHERE order_id = $1 AND status IN ('CREATED', 'PENDING', 'UNKNOWN', 'REVIEW_REQUIRED')",
    )
    .bind(order.order_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(active_attempts, 1);
    let outbox_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox_jobs j
         JOIN payment_intents i ON j.business_key = i.id::text
         WHERE j.kind = 'create_payment' AND i.order_id = $1",
    )
    .bind(order.order_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(outbox_count, 2);
}

#[sqlx::test(migrations = "../../migrations")]
async fn paid_order_settles_via_inquiry_and_blocks_change_without_new_intent(pool: PgPool) {
    seed(&pool).await;
    let router = test_router(&pool);
    let buyer = start_web_session(&router).await;
    let order = create_pending_order(&router, &pool, &buyer, "LINK").await;

    let provider = MockPaymentProvider::new(pool.clone(), CHECKOUT_ORIGIN).unwrap();
    provider
        .record_outcome(&order.merchant_ref, Outcome::Succeeded, Utc::now())
        .await
        .unwrap();

    let change = send(
        &router,
        Method::POST,
        &format!("/api/v1/orders/{}/method-change", order.order_id_str),
        Some(WEB_ORIGIN),
        Some(&buyer.cookie),
        Some(&buyer.csrf_token),
        Some(json!({"payment_attempt_id": order.payment_attempt_id, "method": "PROMPTPAY_QR"})),
    )
    .await;
    assert_eq!(change.status, StatusCode::ACCEPTED, "{}", change.body);
    validate_change_schema(&change.body).unwrap();
    assert_eq!(change.body["state"], "BLOCKED");
    assert!(change.body.get("action").is_none());
    assert!(change.body.get("expires_at").is_none());

    // Paid outcome settled through inquiry exactly once; no new intent, attempt, order or QR.
    assert_eq!(order_status(&pool, order.order_id).await, "PAID");
    assert_eq!(order_generation(&pool, order.order_id).await, 1);
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM settlements WHERE order_id = $1",
            order.order_id
        )
        .await,
        1
    );
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM payment_intents WHERE order_id = $1",
            order.order_id
        )
        .await,
        1
    );
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM payment_attempts WHERE order_id = $1",
            order.order_id
        )
        .await,
        1
    );
    let attempt_status: String =
        sqlx::query_scalar("SELECT status FROM payment_attempts WHERE id = $1")
            .bind(order.attempt_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(attempt_status, "SUCCEEDED");
    let reservations: Vec<(String, i32)> =
        sqlx::query_as("SELECT state, qty FROM inventory_reservations WHERE order_id = $1")
            .bind(order.order_id)
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(reservations, vec![("CONSUMED".to_string(), 2)]);
    let inventory: (i32, i32, i32) = sqlx::query_as(
        "SELECT i.available, i.reserved, i.sold FROM inventory i
         JOIN variants v ON v.id = i.variant_id WHERE v.sku = 'tee-black-m'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(inventory, (3, 0, 2));
    let mc_state: String =
        sqlx::query_scalar("SELECT state FROM method_change_requests WHERE order_id = $1")
            .bind(order.order_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(mc_state, "BLOCKED");

    // Paid order cannot be switched later either.
    let retry = send(
        &router,
        Method::POST,
        &format!("/api/v1/orders/{}/method-change", order.order_id_str),
        Some(WEB_ORIGIN),
        Some(&buyer.cookie),
        Some(&buyer.csrf_token),
        Some(json!({"payment_attempt_id": order.payment_attempt_id, "method": "PROMPTPAY_QR"})),
    )
    .await;
    assert!(
        retry.status.is_client_error(),
        "got {} {}",
        retry.status,
        retry.body
    );
    validate_error_schema(&retry.body).unwrap();
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM payment_intents WHERE order_id = $1",
            order.order_id
        )
        .await,
        1
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn failed_cancel_and_unknown_attempt_block_change_without_new_intent(pool: PgPool) {
    seed(&pool).await;
    let router = test_router(&pool);
    let buyer = start_web_session(&router).await;
    let order = create_pending_order(&router, &pool, &buyer, "LINK").await;

    // Provider reports FAILED instead of accepting cancellation.
    let provider = MockPaymentProvider::new(pool.clone(), CHECKOUT_ORIGIN).unwrap();
    provider
        .record_outcome(&order.merchant_ref, Outcome::Failed, Utc::now())
        .await
        .unwrap();

    let blocked = send(
        &router,
        Method::POST,
        &format!("/api/v1/orders/{}/method-change", order.order_id_str),
        Some(WEB_ORIGIN),
        Some(&buyer.cookie),
        Some(&buyer.csrf_token),
        Some(json!({"payment_attempt_id": order.payment_attempt_id, "method": "PROMPTPAY_QR"})),
    )
    .await;
    assert_eq!(blocked.status, StatusCode::ACCEPTED, "{}", blocked.body);
    validate_change_schema(&blocked.body).unwrap();
    assert_eq!(blocked.body["state"], "BLOCKED");
    assert!(blocked.body.get("action").is_none());
    assert_eq!(order_generation(&pool, order.order_id).await, 1);
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM payment_intents WHERE order_id = $1",
            order.order_id
        )
        .await,
        1
    );
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM payment_attempts WHERE order_id = $1",
            order.order_id
        )
        .await,
        1
    );
    let mc_state: String =
        sqlx::query_scalar("SELECT state FROM method_change_requests WHERE order_id = $1")
            .bind(order.order_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(mc_state, "BLOCKED");
    // GET changeStatus reports the blocked state without issuing an action.
    let status = send(
        &router,
        Method::GET,
        &format!("/api/v1/orders/{}/method-change", order.order_id_str),
        None,
        Some(&buyer.cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status.status, StatusCode::OK);
    validate_change_schema(&status.body).unwrap();
    assert_eq!(status.body["state"], "BLOCKED");
}

#[sqlx::test(migrations = "../../migrations")]
async fn unknown_attempt_escalates_to_review_without_new_intent(pool: PgPool) {
    seed(&pool).await;
    let router = test_router(&pool);
    let buyer = start_web_session(&router).await;
    let order = create_pending_order(&router, &pool, &buyer, "LINK").await;

    sqlx::query("UPDATE payment_attempts SET status = 'UNKNOWN', artifact = NULL WHERE id = $1")
        .bind(order.attempt_id)
        .execute(&pool)
        .await
        .unwrap();

    let blocked = send(
        &router,
        Method::POST,
        &format!("/api/v1/orders/{}/method-change", order.order_id_str),
        Some(WEB_ORIGIN),
        Some(&buyer.cookie),
        Some(&buyer.csrf_token),
        Some(json!({"payment_attempt_id": order.payment_attempt_id, "method": "PROMPTPAY_QR"})),
    )
    .await;
    assert_eq!(blocked.status, StatusCode::ACCEPTED, "{}", blocked.body);
    validate_change_schema(&blocked.body).unwrap();
    assert_eq!(blocked.body["state"], "BLOCKED");
    assert!(blocked.body.get("action").is_none());

    assert_eq!(order_status(&pool, order.order_id).await, "REVIEW_REQUIRED");
    let attempt_status: String =
        sqlx::query_scalar("SELECT status FROM payment_attempts WHERE id = $1")
            .bind(order.attempt_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(attempt_status, "REVIEW_REQUIRED");
    let audit_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE resource_id = $1 AND action LIKE 'METHOD_CHANGE%'",
    )
    .bind(order.order_id.to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(audit_count, 1);
    assert_eq!(order_generation(&pool, order.order_id).await, 1);
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM payment_intents WHERE order_id = $1",
            order.order_id
        )
        .await,
        1
    );
    let mc_state: String =
        sqlx::query_scalar("SELECT state FROM method_change_requests WHERE order_id = $1")
            .bind(order.order_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(mc_state, "BLOCKED");
}

#[sqlx::test(migrations = "../../migrations")]
async fn payment_returns_409_while_cancelling_and_change_status_resolves(pool: PgPool) {
    seed(&pool).await;
    let router = test_router(&pool);
    let buyer = start_web_session(&router).await;
    let other = start_web_session(&router).await;
    let order = create_pending_order(&router, &pool, &buyer, "LINK").await;

    sqlx::query(
        "INSERT INTO method_change_requests (order_id, generation, from_attempt_id, to_method, state)
         VALUES ($1, 1, $2, 'PROMPTPAY_QR', 'CANCELLING')",
    )
    .bind(order.order_id)
    .bind(order.attempt_id)
    .execute(&pool)
    .await
    .unwrap();

    // While CANCELLING, GET payment withholds the old artifact and returns 409 Error schema.
    let hidden = send(
        &router,
        Method::GET,
        &format!("/api/v1/orders/{}/payment", order.order_id_str),
        None,
        Some(&buyer.cookie),
        None,
        None,
    )
    .await;
    assert_eq!(hidden.status, StatusCode::CONFLICT, "{}", hidden.body);
    validate_error_schema(&hidden.body).unwrap();
    assert!(hidden.body.get("checkout_url").is_none());
    assert!(hidden.body.get("qr_ref").is_none());

    // Another session still gets not-found/forbidden and never sees the 409 artifact state.
    let other_read = send(
        &router,
        Method::GET,
        &format!("/api/v1/orders/{}/payment", order.order_id_str),
        None,
        Some(&other.cookie),
        None,
        None,
    )
    .await;
    assert!(matches!(
        other_read.status,
        StatusCode::FORBIDDEN | StatusCode::NOT_FOUND
    ));
    validate_error_schema(&other_read.body).unwrap();

    // GET changeStatus resumes the cancelled request and returns an awaiting action.
    let status = send(
        &router,
        Method::GET,
        &format!("/api/v1/orders/{}/method-change", order.order_id_str),
        None,
        Some(&buyer.cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status.status, StatusCode::OK, "{}", status.body);
    validate_change_schema(&status.body).unwrap();
    assert_eq!(status.body["state"], "AWAITING_CONFIRMATION");
    assert_eq!(status.body["action"]["method"], "PROMPTPAY_QR");

    // After resolution the old artifact is still hidden (attempt CANCELLED, no 409 now).
    let after = send(
        &router,
        Method::GET,
        &format!("/api/v1/orders/{}/payment", order.order_id_str),
        None,
        Some(&buyer.cookie),
        None,
        None,
    )
    .await;
    assert_eq!(after.status, StatusCode::OK);
    validate_payment_schema(&after.body).unwrap();
    assert_eq!(after.body["status"], "CANCELLED");
    assert!(after.body.get("checkout_url").is_none());
}
