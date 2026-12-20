//! T026 — OpenAPI contract tests for Website endpoints (FR-001, FR-003, FR-005, FR-007, E08).
//!
//! Validates exact request/response schemas against `contracts/openapi.yaml` for:
//! `startSession`, `products`, `history`, `chat`, `events`, `cart`, `updateCart`,
//! `address`, `quote`, `confirm`, `order`, and `payment`.
//!
//! Includes:
//! - Strict `additionalProperties: false` and required-field validation for every schema
//! - `Payment` `oneOf` artifact enforcement (`PENDING` requires matching `checkout_url` or `qr_ref`
//!   exclusively; rejects both, neither, wrong method, non-HTTPS URL, and artifacts on non-`PENDING`)
//! - Origin, HttpOnly/SameSite=Lax session cookie, and `X-CSRF-Token` checks
//! - Cross-session authorization isolation (E08)
//! - SSE `Last-Event-ID` replay without re-POSTing

use std::{collections::BTreeSet, path::PathBuf, time::Duration};

use api::{ApiConfig, app};
use application::settlement::{
    EvidenceSource, MOCK_MODE, MOCK_PROVIDER, PaymentEvidence, ProviderOutcome,
    apply_payment_evidence,
};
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
// OpenAPI 3.1 Schema Validators (`contracts/openapi.yaml`)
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

fn require_non_neg_i64(obj: &Map<String, Value>, field: &str, min: i64) -> Result<i64, String> {
    let Some(n) = obj.get(field).and_then(Value::as_i64) else {
        return Err(format!("`{field}` must be an integer"));
    };
    if n < min {
        return Err(format!("`{field}` ({n}) must be >= {min}"));
    }
    Ok(n)
}

fn require_rfc3339(obj: &Map<String, Value>, field: &str) -> Result<DateTime<Utc>, String> {
    let s = require_non_empty_str(obj, field)?;
    DateTime::parse_from_rfc3339(s)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|err| format!("`{field}` must be RFC3339 date-time: {err}"))
}

pub fn validate_error_schema(value: &Value) -> Result<(), String> {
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

pub fn validate_item_schema(value: &Value) -> Result<(), String> {
    let obj = expect_exact_keys(value, &["variant_id", "quantity", "unit_price_minor"], &[])?;
    require_non_empty_str(obj, "variant_id")?;
    require_non_neg_i64(obj, "quantity", 1)?;
    require_non_neg_i64(obj, "unit_price_minor", 0)?;
    Ok(())
}

pub fn validate_cart_schema(value: &Value) -> Result<(), String> {
    let obj = expect_exact_keys(value, &["cart_id", "version", "items"], &[])?;
    require_non_empty_str(obj, "cart_id")?;
    require_non_neg_i64(obj, "version", 0)?;
    let Some(items) = obj.get("items").and_then(Value::as_array) else {
        return Err("`items` must be an array".into());
    };
    for item in items {
        validate_item_schema(item)?;
    }
    Ok(())
}

pub fn validate_action_schema(value: &Value) -> Result<(), String> {
    let obj = expect_exact_keys(value, &["method", "action_ref"], &[])?;
    let method = require_non_empty_str(obj, "method")?;
    if !matches!(method, "LINK" | "PROMPTPAY_QR") {
        return Err(format!("invalid Action.method `{method}`"));
    }
    require_non_empty_str(obj, "action_ref")?;
    Ok(())
}

pub fn validate_quote_schema(value: &Value) -> Result<(), String> {
    let obj = expect_exact_keys(
        value,
        &[
            "quote_id",
            "version",
            "items",
            "subtotal_minor",
            "discount_minor",
            "shipping_minor",
            "tax_policy",
            "tax_minor",
            "amount_minor",
            "currency",
            "expires_at",
            "actions",
        ],
        &[],
    )?;
    require_non_empty_str(obj, "quote_id")?;
    require_non_neg_i64(obj, "version", 0)?;
    let Some(items) = obj.get("items").and_then(Value::as_array) else {
        return Err("Quote.items must be an array".into());
    };
    for item in items {
        validate_item_schema(item)?;
    }
    require_non_neg_i64(obj, "subtotal_minor", 0)?;
    require_non_neg_i64(obj, "discount_minor", 0)?;
    require_non_neg_i64(obj, "shipping_minor", 0)?;
    require_non_empty_str(obj, "tax_policy")?;
    require_non_neg_i64(obj, "tax_minor", 0)?;
    require_non_neg_i64(obj, "amount_minor", 0)?;
    if require_non_empty_str(obj, "currency")? != "THB" {
        return Err("Quote.currency must be THB".into());
    }
    require_rfc3339(obj, "expires_at")?;
    let Some(actions) = obj.get("actions").and_then(Value::as_array) else {
        return Err("Quote.actions must be an array".into());
    };
    for action in actions {
        validate_action_schema(action)?;
    }
    Ok(())
}

pub fn validate_order_schema(value: &Value) -> Result<(), String> {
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
    require_non_neg_i64(obj, "amount_minor", 0)?;
    if require_non_empty_str(obj, "currency")? != "THB" {
        return Err("Order.currency must be THB".into());
    }
    let Some(items) = obj.get("items").and_then(Value::as_array) else {
        return Err("Order.items must be an array".into());
    };
    for item in items {
        validate_item_schema(item)?;
    }
    Ok(())
}

pub fn validate_payment_schema(value: &Value) -> Result<(), String> {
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
    require_non_neg_i64(obj, "amount_minor", 0)?;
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
            return Err("checkout_url must start with https://".into());
        }
        let parsed = Url::parse(url_str).map_err(|err| format!("invalid checkout_url: {err}"))?;
        if parsed.host_str().is_none() || !url_str["https://".len()..].contains('/') {
            return Err("checkout_url must match ^https://[^/\\s]+/".into());
        }
    }
    if has_qr {
        require_non_empty_str(obj, "qr_ref")?;
    }

    // OpenAPI `oneOf` rule for Payment artifacts:
    match (status, method, has_url, has_qr) {
        ("PENDING", "LINK", true, false) => Ok(()),
        ("PENDING", "PROMPTPAY_QR", false, true) => Ok(()),
        (s, _, false, false) if s != "PENDING" => Ok(()),
        _ => Err(format!(
            "Payment artifact oneOf violated for status={status}, method={method}, has_url={has_url}, has_qr={has_qr}"
        )),
    }
}

pub fn validate_products_schema(value: &Value) -> Result<(), String> {
    let Some(products) = value.as_array() else {
        return Err("products response must be an array".into());
    };
    for product in products {
        let obj = expect_exact_keys(
            product,
            &["product_id", "name", "name_en", "category", "variants"],
            &[],
        )?;
        require_non_empty_str(obj, "product_id")?;
        require_non_empty_str(obj, "name")?;
        let Some(variants) = obj.get("variants").and_then(Value::as_array) else {
            return Err("product.variants must be an array".into());
        };
        for variant in variants {
            let v = expect_exact_keys(
                variant,
                &[
                    "variant_id",
                    "sku",
                    "image_key",
                    "color_th",
                    "color_en",
                    "size",
                    "price_minor",
                    "available",
                ],
                &[],
            )?;
            require_non_empty_str(v, "variant_id")?;
            require_non_neg_i64(v, "price_minor", 0)?;
            require_non_neg_i64(v, "available", 0)?;
        }
    }
    Ok(())
}

pub fn validate_history_schema(value: &Value) -> Result<(), String> {
    let Some(messages) = value.as_array() else {
        return Err("chat history must be an array".into());
    };
    for msg in messages {
        let obj = expect_exact_keys(msg, &["message_id", "text", "role"], &[])?;
        require_non_empty_str(obj, "message_id")?;
        require_non_empty_str(obj, "text")?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Pure Schema Contract Test (verifies Payment `oneOf` rejection rules)
// ---------------------------------------------------------------------------

#[test]
fn payment_schema_enforces_pending_artifact_exclusivity_and_method_matching() {
    let base_link = json!({
        "order_id": Uuid::new_v4().to_string(),
        "payment_attempt_id": Uuid::new_v4().to_string(),
        "method": "LINK",
        "mode": "mock",
        "status": "PENDING",
        "amount_minor": 21500,
        "currency": "THB",
        "checkout_url": "https://mock-shop.example.invalid/mock/checkout?order_id=1&checkout_ref=2",
        "expires_at": "2026-12-16T10:00:00Z"
    });
    assert!(validate_payment_schema(&base_link).is_ok());

    let valid_qr = json!({
        "order_id": Uuid::new_v4().to_string(),
        "payment_attempt_id": Uuid::new_v4().to_string(),
        "method": "PROMPTPAY_QR",
        "mode": "mock",
        "status": "PENDING",
        "amount_minor": 21500,
        "currency": "THB",
        "qr_ref": "TEST-PROMPTPAY-123",
        "expires_at": "2026-12-16T10:00:00Z"
    });
    assert!(validate_payment_schema(&valid_qr).is_ok());

    // Reject both checkout_url and qr_ref on PENDING
    let mut both = base_link.clone();
    both["qr_ref"] = json!("TEST-PROMPTPAY-123");
    assert!(validate_payment_schema(&both).is_err());

    // Reject missing both checkout_url and qr_ref on PENDING
    let mut neither = base_link.clone();
    neither.as_object_mut().unwrap().remove("checkout_url");
    assert!(validate_payment_schema(&neither).is_err());

    // Reject wrong method artifact (LINK with qr_ref, PROMPTPAY_QR with checkout_url)
    let mut link_with_qr = neither.clone();
    link_with_qr["qr_ref"] = json!("TEST-PROMPTPAY-123");
    assert!(validate_payment_schema(&link_with_qr).is_err());

    let mut qr_with_url = base_link.clone();
    qr_with_url["method"] = json!("PROMPTPAY_QR");
    assert!(validate_payment_schema(&qr_with_url).is_err());

    // Reject non-HTTPS checkout_url
    let mut http_url = base_link.clone();
    http_url["checkout_url"] = json!("http://mock-shop.example.invalid/mock/checkout");
    assert!(validate_payment_schema(&http_url).is_err());

    // Reject any artifact in non-PENDING statuses
    for non_pending in [
        "CREATED",
        "UNKNOWN",
        "SUCCEEDED",
        "FAILED",
        "EXPIRED",
        "CANCELLED",
        "REVIEW_REQUIRED",
    ] {
        let mut bad = base_link.clone();
        bad["status"] = json!(non_pending);
        assert!(
            validate_payment_schema(&bad).is_err(),
            "status {non_pending} must forbid checkout_url"
        );

        let mut clean = neither.clone();
        clean["status"] = json!(non_pending);
        assert!(
            validate_payment_schema(&clean).is_ok(),
            "status {non_pending} without artifact must pass"
        );
    }
}

// ---------------------------------------------------------------------------
// HTTP Helpers for Router Contract Tests
// ---------------------------------------------------------------------------

struct WebSession {
    cookie: String,
    csrf_token: String,
}

struct HttpReply {
    status: StatusCode,
    headers: http::HeaderMap,
    body: BytesOrJson,
}

enum BytesOrJson {
    Json(Value),
    Text(String),
}

impl HttpReply {
    fn json(&self) -> &Value {
        match &self.body {
            BytesOrJson::Json(val) => val,
            BytesOrJson::Text(raw) => panic!("expected JSON response, got text: {raw}"),
        }
    }

    fn text(&self) -> &str {
        match &self.body {
            BytesOrJson::Text(raw) => raw,
            BytesOrJson::Json(val) => panic!("expected text/event-stream, got JSON: {val}"),
        }
    }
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

#[allow(clippy::too_many_arguments)]
async fn send(
    router: &Router,
    method: Method,
    uri: &str,
    origin: Option<&str>,
    cookie: Option<&str>,
    csrf: Option<&str>,
    extra_headers: &[(&str, &str)],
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
    for &(k, v) in extra_headers {
        builder = builder.header(k, v);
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
    let headers = response.headers().clone();
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");

    let collected = tokio::time::timeout(Duration::from_secs(2), response.into_body().collect())
        .await
        .expect("response body within timeout")
        .unwrap()
        .to_bytes();

    let parsed = if content_type.starts_with("text/event-stream") {
        BytesOrJson::Text(String::from_utf8_lossy(&collected).into_owned())
    } else if collected.is_empty() {
        BytesOrJson::Text(String::new())
    } else {
        match serde_json::from_slice::<Value>(&collected) {
            Ok(v) => BytesOrJson::Json(v),
            Err(_) => BytesOrJson::Text(String::from_utf8_lossy(&collected).into_owned()),
        }
    };

    HttpReply {
        status,
        headers,
        body: parsed,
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
        &[],
        Some(json!({})),
    )
    .await;
    assert_eq!(
        reply.status,
        StatusCode::CREATED,
        "startSession must return 201"
    );
    let obj = expect_exact_keys(reply.json(), &["csrf_token"], &[]).unwrap();
    let csrf_token = require_non_empty_str(obj, "csrf_token").unwrap().to_owned();

    let set_cookie = reply
        .headers
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .expect("startSession must issue Set-Cookie");
    let lower = set_cookie.to_ascii_lowercase();
    assert!(
        lower.contains("httponly"),
        "cookie must be HttpOnly: {set_cookie}"
    );
    assert!(
        lower.contains("samesite=lax"),
        "cookie must be SameSite=Lax: {set_cookie}"
    );
    assert!(
        lower.contains("secure"),
        "cookie must include Secure when configured: {set_cookie}"
    );
    let cookie_pair = set_cookie
        .split(';')
        .next()
        .expect("session=<value>")
        .trim()
        .to_owned();
    assert!(cookie_pair.starts_with("session="));

    WebSession {
        cookie: cookie_pair,
        csrf_token,
    }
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

// ---------------------------------------------------------------------------
// Security hardening: rate limits and concurrency caps
// ---------------------------------------------------------------------------

#[sqlx::test(migrations = "../../migrations")]
async fn repeated_session_creation_is_rate_limited(pool: PgPool) {
    let router = test_router(&pool);
    for _ in 0..60 {
        let reply = send(
            &router,
            Method::POST,
            "/api/v1/sessions",
            Some(WEB_ORIGIN),
            None,
            None,
            &[],
            Some(json!({})),
        )
        .await;
        assert_eq!(reply.status, StatusCode::CREATED);
    }
    let blocked = send(
        &router,
        Method::POST,
        "/api/v1/sessions",
        Some(WEB_ORIGIN),
        None,
        None,
        &[],
        Some(json!({})),
    )
    .await;
    assert_eq!(blocked.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(blocked.json()["code"], "RATE_LIMITED");
}

#[sqlx::test(migrations = "../../migrations")]
async fn concurrent_event_streams_are_capped_per_session(pool: PgPool) {
    let router = test_router(&pool);
    let session = start_web_session(&router).await;
    let open_stream = |router: Router, cookie: String| async move {
        router
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/api/v1/events")
                    .header(header::COOKIE, cookie)
                    .header(header::ACCEPT, "text/event-stream")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
    };

    let mut streams = Vec::new();
    for _ in 0..4 {
        let response = open_stream(router.clone(), session.cookie.clone()).await;
        assert_eq!(response.status(), StatusCode::OK);
        streams.push(response);
    }
    let blocked = open_stream(router.clone(), session.cookie.clone()).await;
    assert_eq!(blocked.status(), StatusCode::TOO_MANY_REQUESTS);

    drop(streams);
    let reopened = open_stream(router.clone(), session.cookie.clone()).await;
    assert_eq!(reopened.status(), StatusCode::OK);
}

// ---------------------------------------------------------------------------
// Endpoint Contract Tests (Red before T028/T029, Green when T028/T029 land)
// ---------------------------------------------------------------------------

#[sqlx::test(migrations = "../../migrations")]
async fn session_origin_csrf_and_error_schema_contract(pool: PgPool) {
    seed(&pool).await;
    let router = test_router(&pool);

    // Disallowed Origin on startSession -> 403 Error schema, no cookie.
    let bad_origin = send(
        &router,
        Method::POST,
        "/api/v1/sessions",
        Some("https://evil.example.invalid"),
        None,
        None,
        &[],
        Some(json!({})),
    )
    .await;
    assert_eq!(bad_origin.status, StatusCode::FORBIDDEN);
    validate_error_schema(bad_origin.json()).unwrap();
    assert!(bad_origin.headers.get(header::SET_COOKIE).is_none());

    // Unexpected extra field on startSession -> 400 Error schema.
    let bad_body = send(
        &router,
        Method::POST,
        "/api/v1/sessions",
        Some(WEB_ORIGIN),
        None,
        None,
        &[],
        Some(json!({"unexpected": true})),
    )
    .await;
    assert_eq!(bad_body.status, StatusCode::BAD_REQUEST);
    validate_error_schema(bad_body.json()).unwrap();

    // Unauthenticated reads -> 401 Error schema.
    for path in [
        "/api/v1/products",
        "/api/v1/cart",
        "/api/v1/chat/messages",
        "/api/v1/events",
    ] {
        let unauth = send(&router, Method::GET, path, None, None, None, &[], None).await;
        assert_eq!(
            unauth.status,
            StatusCode::UNAUTHORIZED,
            "GET {path} without session"
        );
        validate_error_schema(unauth.json()).unwrap();
    }

    let session = start_web_session(&router).await;

    // Missing or wrong X-CSRF-Token on mutating POST -> 403 Error schema.
    let no_csrf = send(
        &router,
        Method::POST,
        "/api/v1/cart/items",
        Some(WEB_ORIGIN),
        Some(&session.cookie),
        None,
        &[],
        Some(json!({
            "variant_id": Uuid::new_v4().to_string(),
            "quantity": 1,
            "expected_version": 1
        })),
    )
    .await;
    assert_eq!(no_csrf.status, StatusCode::FORBIDDEN);
    validate_error_schema(no_csrf.json()).unwrap();

    let wrong_csrf = send(
        &router,
        Method::POST,
        "/api/v1/cart/items",
        Some(WEB_ORIGIN),
        Some(&session.cookie),
        Some("forged-csrf-token"),
        &[],
        Some(json!({
            "variant_id": Uuid::new_v4().to_string(),
            "quantity": 1,
            "expected_version": 1
        })),
    )
    .await;
    assert_eq!(wrong_csrf.status, StatusCode::FORBIDDEN);
    validate_error_schema(wrong_csrf.json()).unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn full_web_link_openapi_contract_and_cross_session_isolation(pool: PgPool) {
    seed(&pool).await;
    let router = test_router(&pool);
    let buyer_a = start_web_session(&router).await;
    let buyer_b = start_web_session(&router).await;

    // 1. Browse catalog (`products`)
    let products_reply = send(
        &router,
        Method::GET,
        "/api/v1/products",
        None,
        Some(&buyer_a.cookie),
        None,
        &[],
        None,
    )
    .await;
    assert_eq!(products_reply.status, StatusCode::OK);
    validate_products_schema(products_reply.json()).unwrap();

    let tee_variant_id: String =
        sqlx::query_scalar("SELECT id::text FROM variants WHERE sku = 'tee-black-m'")
            .fetch_one(&pool)
            .await
            .unwrap();

    // 2. Read empty owned cart (`cart`)
    let cart_reply = send(
        &router,
        Method::GET,
        "/api/v1/cart",
        None,
        Some(&buyer_a.cookie),
        None,
        &[],
        None,
    )
    .await;
    assert_eq!(cart_reply.status, StatusCode::OK);
    validate_cart_schema(cart_reply.json()).unwrap();
    let cart_id = cart_reply.json()["cart_id"].as_str().unwrap().to_owned();
    let v1 = cart_reply.json()["version"].as_i64().unwrap();

    // 3. Update cart (`updateCart`): 1 -> 2 items, and reject stale version
    let add_one = send(
        &router,
        Method::POST,
        "/api/v1/cart/items",
        Some(WEB_ORIGIN),
        Some(&buyer_a.cookie),
        Some(&buyer_a.csrf_token),
        &[],
        Some(json!({
            "variant_id": tee_variant_id,
            "quantity": 1,
            "expected_version": v1
        })),
    )
    .await;
    assert_eq!(add_one.status, StatusCode::OK);
    validate_cart_schema(add_one.json()).unwrap();
    let v2 = add_one.json()["version"].as_i64().unwrap();

    let set_two = send(
        &router,
        Method::POST,
        "/api/v1/cart/items",
        Some(WEB_ORIGIN),
        Some(&buyer_a.cookie),
        Some(&buyer_a.csrf_token),
        &[],
        Some(json!({
            "variant_id": tee_variant_id,
            "quantity": 2,
            "expected_version": v2
        })),
    )
    .await;
    assert_eq!(set_two.status, StatusCode::OK);
    validate_cart_schema(set_two.json()).unwrap();
    let v3 = set_two.json()["version"].as_i64().unwrap();

    let stale_cart = send(
        &router,
        Method::POST,
        "/api/v1/cart/items",
        Some(WEB_ORIGIN),
        Some(&buyer_a.cookie),
        Some(&buyer_a.csrf_token),
        &[],
        Some(json!({
            "variant_id": tee_variant_id,
            "quantity": 1,
            "expected_version": v1
        })),
    )
    .await;
    assert_eq!(stale_cart.status, StatusCode::CONFLICT);
    validate_error_schema(stale_cart.json()).unwrap();
    assert_eq!(stale_cart.json()["code"], "STALE_CART");

    // 4. Save delivery address (`address`) + reject cross-session cart_id (E08)
    let cross_addr = send(
        &router,
        Method::POST,
        "/api/v1/addresses",
        Some(WEB_ORIGIN),
        Some(&buyer_b.cookie),
        Some(&buyer_b.csrf_token),
        &[],
        Some(json!({
            "cart_id": cart_id,
            "recipient": "Intruder",
            "phone": "0899999999",
            "address": "99 Nowhere",
            "postal_code": "10110"
        })),
    )
    .await;
    assert!(matches!(
        cross_addr.status,
        StatusCode::FORBIDDEN | StatusCode::NOT_FOUND
    ));
    validate_error_schema(cross_addr.json()).unwrap();

    let bad_phone = send(
        &router,
        Method::POST,
        "/api/v1/addresses",
        Some(WEB_ORIGIN),
        Some(&buyer_a.cookie),
        Some(&buyer_a.csrf_token),
        &[],
        Some(json!({
            "cart_id": cart_id,
            "recipient": "สมชาย ใจดี",
            "phone": "08123abc",
            "address": "123 สุขุมวิท",
            "postal_code": "10110"
        })),
    )
    .await;
    assert_eq!(bad_phone.status, StatusCode::BAD_REQUEST);
    validate_error_schema(bad_phone.json()).unwrap();

    let addr_reply = send(
        &router,
        Method::POST,
        "/api/v1/addresses",
        Some(WEB_ORIGIN),
        Some(&buyer_a.cookie),
        Some(&buyer_a.csrf_token),
        &[],
        Some(json!({
            "cart_id": cart_id,
            "recipient": "สมชาย ใจดี",
            "phone": "081-234-5678",
            "address": "123 สุขุมวิท",
            "postal_code": "10110"
        })),
    )
    .await;
    assert_eq!(addr_reply.status, StatusCode::CREATED);
    let addr_obj = expect_exact_keys(addr_reply.json(), &["address_ref"], &[]).unwrap();
    let address_ref = require_non_empty_str(addr_obj, "address_ref")
        .unwrap()
        .to_owned();
    let stored_phone: String = sqlx::query_scalar("SELECT phone FROM addresses WHERE id = $1")
        .bind(Uuid::parse_str(&address_ref).unwrap())
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(stored_phone, "0812345678");

    // 5. Request quote (`quote`) — client cannot inject amount_minor (`additionalProperties: false`)
    let tampered_quote = send(
        &router,
        Method::POST,
        "/api/v1/checkout/quote",
        Some(WEB_ORIGIN),
        Some(&buyer_a.cookie),
        Some(&buyer_a.csrf_token),
        &[],
        Some(json!({
            "cart_id": cart_id,
            "cart_version": v3,
            "address_ref": address_ref,
            "shipping_option": "STANDARD",
            "amount_minor": 100
        })),
    )
    .await;
    assert_eq!(tampered_quote.status, StatusCode::BAD_REQUEST);
    validate_error_schema(tampered_quote.json()).unwrap();

    let quote_reply = send(
        &router,
        Method::POST,
        "/api/v1/checkout/quote",
        Some(WEB_ORIGIN),
        Some(&buyer_a.cookie),
        Some(&buyer_a.csrf_token),
        &[],
        Some(json!({
            "cart_id": cart_id,
            "cart_version": v3,
            "address_ref": address_ref,
            "shipping_option": "STANDARD"
        })),
    )
    .await;
    assert_eq!(quote_reply.status, StatusCode::OK);
    validate_quote_schema(quote_reply.json()).unwrap();
    let q = quote_reply.json();
    assert_eq!(q["subtotal_minor"], 20_000);
    assert_eq!(q["discount_minor"], 2_000);
    assert_eq!(q["shipping_minor"], 3_500);
    assert_eq!(q["amount_minor"], 21_500);
    assert_eq!(q["currency"], "THB");

    let quote_id = q["quote_id"].as_str().unwrap().to_owned();
    let quote_version = q["version"].as_i64().unwrap();
    let link_action_ref = q["actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["method"] == "LINK")
        .expect("LINK action present")["action_ref"]
        .as_str()
        .unwrap()
        .to_owned();

    // 6. Confirm checkout (`confirm`) + replay idempotency
    let confirm_body = json!({
        "quote_id": quote_id,
        "quote_version": quote_version,
        "action_ref": link_action_ref,
        "method": "LINK"
    });
    let confirm_reply = send(
        &router,
        Method::POST,
        "/api/v1/checkout/confirm",
        Some(WEB_ORIGIN),
        Some(&buyer_a.cookie),
        Some(&buyer_a.csrf_token),
        &[],
        Some(confirm_body.clone()),
    )
    .await;
    assert_eq!(confirm_reply.status, StatusCode::OK);
    validate_order_schema(confirm_reply.json()).unwrap();
    let order_id = confirm_reply.json()["order_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(confirm_reply.json()["amount_minor"], 21_500);
    assert_eq!(confirm_reply.json()["status"], "PENDING_PAYMENT");

    // A chat reset must leave the confirmed quote, order and payment usable.
    let cleared = send(
        &router,
        Method::DELETE,
        "/api/v1/chat/messages",
        Some(WEB_ORIGIN),
        Some(&buyer_a.cookie),
        Some(&buyer_a.csrf_token),
        &[],
        None,
    )
    .await;
    assert_eq!(cleared.status, StatusCode::OK);
    let replay_confirm = send(
        &router,
        Method::POST,
        "/api/v1/checkout/confirm",
        Some(WEB_ORIGIN),
        Some(&buyer_a.cookie),
        Some(&buyer_a.csrf_token),
        &[],
        Some(confirm_body),
    )
    .await;
    assert_eq!(replay_confirm.status, StatusCode::OK);
    assert_eq!(replay_confirm.json()["order_id"], order_id);

    // 7. Read order & payment (`order`, `payment`) before and after worker MCP creation
    let pre_worker_payment = send(
        &router,
        Method::GET,
        &format!("/api/v1/orders/{order_id}/payment"),
        None,
        Some(&buyer_a.cookie),
        None,
        &[],
        None,
    )
    .await;
    assert_eq!(pre_worker_payment.status, StatusCode::OK);
    validate_payment_schema(pre_worker_payment.json()).unwrap();
    assert_eq!(pre_worker_payment.json()["status"], "CREATED");

    // Cross-session Buyer B cannot read Buyer A's order or payment (E08).
    for path in [
        format!("/api/v1/orders/{order_id}"),
        format!("/api/v1/orders/{order_id}/payment"),
    ] {
        let forbidden = send(
            &router,
            Method::GET,
            &path,
            None,
            Some(&buyer_b.cookie),
            None,
            &[],
            None,
        )
        .await;
        assert!(matches!(
            forbidden.status,
            StatusCode::FORBIDDEN | StatusCode::NOT_FOUND
        ));
        validate_error_schema(forbidden.json()).unwrap();
    }

    // Worker creates the LINK artifact over real MCP stdio.
    let gateway = McpPaymentGateway::new(
        pool.clone(),
        mcp_server_bin(),
        db_url(&pool),
        CHECKOUT_ORIGIN,
    )
    .unwrap();
    let created = process_next_create_payment_job(
        &pool,
        &gateway,
        &CreatePaymentConfig::new(CHECKOUT_ORIGIN),
    )
    .await
    .unwrap();
    let CreatePaymentOutcome::Recorded { provider_ref, .. } = created else {
        panic!("expected Recorded payment, got {created:?}");
    };

    let pending_payment = send(
        &router,
        Method::GET,
        &format!("/api/v1/orders/{order_id}/payment"),
        None,
        Some(&buyer_a.cookie),
        None,
        &[],
        None,
    )
    .await;
    assert_eq!(pending_payment.status, StatusCode::OK);
    validate_payment_schema(pending_payment.json()).unwrap();
    assert_eq!(pending_payment.json()["status"], "PENDING");
    assert_eq!(pending_payment.json()["method"], "LINK");
    assert!(
        pending_payment.json()["checkout_url"]
            .as_str()
            .unwrap()
            .starts_with(CHECKOUT_ORIGIN)
    );

    // Settle payment -> GET order shows PAID and GET payment shows SUCCEEDED without checkout_url.
    let order_uuid = Uuid::parse_str(&order_id).unwrap();
    let merchant_ref: String =
        sqlx::query_scalar("SELECT merchant_ref FROM payment_intents WHERE order_id = $1")
            .bind(order_uuid)
            .fetch_one(&pool)
            .await
            .unwrap();
    let provider = MockPaymentProvider::new(pool.clone(), CHECKOUT_ORIGIN).unwrap();
    let paid = provider
        .record_outcome(&merchant_ref, Outcome::Succeeded, Utc::now())
        .await
        .unwrap();
    let admin_credential = api::admin::provision(&pool, "operations-test", "OPERATIONS")
        .await
        .unwrap();
    let login = send(
        &router,
        Method::POST,
        "/api/v1/admin/login",
        Some(WEB_ORIGIN),
        None,
        None,
        &[],
        Some(json!({ "handle": "operations-test", "credential": admin_credential })),
    )
    .await;
    assert_eq!(login.status, StatusCode::OK);
    let admin_cookie = login.headers[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap();
    let admin_csrf = login.json()["csrf_token"].as_str().unwrap();
    for queued in [true, false] {
        let reply = send(
            &router,
            Method::POST,
            &format!("/api/v1/admin/orders/{order_id}/reconcile"),
            Some(WEB_ORIGIN),
            Some(admin_cookie),
            Some(admin_csrf),
            &[],
            None,
        )
        .await;
        assert_eq!(reply.status, StatusCode::ACCEPTED, "{:?}", reply.json());
        assert_eq!(reply.json()["queued"], queued);
    }
    worker::reconcile::reconcile_admin_request(&pool, &provider)
        .await
        .unwrap();
    let metrics = send(
        &router,
        Method::GET,
        "/api/v1/admin/operations",
        None,
        Some(admin_cookie),
        None,
        &[],
        None,
    )
    .await;
    assert_eq!(metrics.status, StatusCode::OK, "{:?}", metrics.json());
    assert_eq!(metrics.json()["metrics"]["payment_jobs_waiting"], 0);

    // A later independent provider notification sees the same settlement.
    apply_payment_evidence(
        &pool,
        &PaymentEvidence {
            source: EvidenceSource::Notification,
            event_key: "evt-web-contract-paid".into(),
            provider: MOCK_PROVIDER.into(),
            mode: MOCK_MODE.into(),
            merchant_ref,
            provider_ref: provider_ref.to_string(),
            order_id: order_uuid,
            amount_minor: 21_500,
            currency: "THB".into(),
            outcome: ProviderOutcome::Succeeded,
            paid_at: paid.paid_at,
            observed_at: Utc::now(),
        },
    )
    .await
    .unwrap();

    let paid_order = send(
        &router,
        Method::GET,
        &format!("/api/v1/orders/{order_id}"),
        None,
        Some(&buyer_a.cookie),
        None,
        &[],
        None,
    )
    .await;
    assert_eq!(paid_order.status, StatusCode::OK);
    validate_order_schema(paid_order.json()).unwrap();
    assert_eq!(paid_order.json()["status"], "PAID");

    let succeeded_payment = send(
        &router,
        Method::GET,
        &format!("/api/v1/orders/{order_id}/payment"),
        None,
        Some(&buyer_a.cookie),
        None,
        &[],
        None,
    )
    .await;
    assert_eq!(succeeded_payment.status, StatusCode::OK);
    validate_payment_schema(succeeded_payment.json()).unwrap();
    assert_eq!(succeeded_payment.json()["status"], "SUCCEEDED");
    let stock: (i32, i32, i32) = sqlx::query_as(
        "SELECT available, reserved, sold FROM inventory
         WHERE variant_id = (SELECT id FROM variants WHERE sku = 'tee-black-m')",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(stock, (3, 0, 2));
    let settled: i64 = sqlx::query_scalar("SELECT count(*) FROM settlements WHERE order_id = $1")
        .bind(order_uuid)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(settled, 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn chat_idempotency_history_and_sse_replay_without_duplicate_post(pool: PgPool) {
    seed(&pool).await;
    let router = test_router(&pool);
    let buyer_a = start_web_session(&router).await;
    let buyer_b = start_web_session(&router).await;

    let msg_req = json!({
        "client_message_id": "client-msg-001",
        "text": "หาเสื้อดำไซซ์ M"
    });
    let first_chat = send(
        &router,
        Method::POST,
        "/api/v1/chat/messages",
        Some(WEB_ORIGIN),
        Some(&buyer_a.cookie),
        Some(&buyer_a.csrf_token),
        &[],
        Some(msg_req.clone()),
    )
    .await;
    assert_eq!(first_chat.status, StatusCode::ACCEPTED);
    let first_obj = expect_exact_keys(first_chat.json(), &["message_id"], &[]).unwrap();
    let msg_id = require_non_empty_str(first_obj, "message_id")
        .unwrap()
        .to_owned();

    // Duplicate client_message_id returns the same message_id without double-recording.
    let dup_chat = send(
        &router,
        Method::POST,
        "/api/v1/chat/messages",
        Some(WEB_ORIGIN),
        Some(&buyer_a.cookie),
        Some(&buyer_a.csrf_token),
        &[],
        Some(msg_req),
    )
    .await;
    assert_eq!(dup_chat.status, StatusCode::ACCEPTED);
    assert_eq!(dup_chat.json()["message_id"], msg_id);

    // History returns Buyer A's messages only; Buyer B sees empty history.
    let history_a = send(
        &router,
        Method::GET,
        "/api/v1/chat/messages",
        None,
        Some(&buyer_a.cookie),
        None,
        &[],
        None,
    )
    .await;
    assert_eq!(history_a.status, StatusCode::OK);
    validate_history_schema(history_a.json()).unwrap();
    assert!(!history_a.json().as_array().unwrap().is_empty());

    let history_b = send(
        &router,
        Method::GET,
        "/api/v1/chat/messages",
        None,
        Some(&buyer_b.cookie),
        None,
        &[],
        None,
    )
    .await;
    assert_eq!(history_b.status, StatusCode::OK);
    validate_history_schema(history_b.json()).unwrap();
    assert!(history_b.json().as_array().unwrap().is_empty());

    // Send a second chat message so there are multiple SSE events in the session stream.
    let second_chat = send(
        &router,
        Method::POST,
        "/api/v1/chat/messages",
        Some(WEB_ORIGIN),
        Some(&buyer_a.cookie),
        Some(&buyer_a.csrf_token),
        &[],
        Some(json!({
            "client_message_id": "client-msg-002",
            "text": "ค่าส่งเท่าไหร่"
        })),
    )
    .await;
    assert_eq!(second_chat.status, StatusCode::ACCEPTED);

    // Connect to SSE and read initial replay batch.
    let sse_initial = send(
        &router,
        Method::GET,
        "/api/v1/events",
        None,
        Some(&buyer_a.cookie),
        None,
        &[],
        None,
    )
    .await;
    assert_eq!(sse_initial.status, StatusCode::OK);
    let ids_initial: Vec<i64> = sse_initial
        .text()
        .lines()
        .filter_map(|line| line.strip_prefix("id: "))
        .filter_map(|raw| raw.trim().parse().ok())
        .collect();
    assert!(
        ids_initial.len() >= 2,
        "expected at least 2 SSE events, got {:?}",
        sse_initial.text()
    );
    let first_cursor = ids_initial[0];

    // Reconnect with Last-Event-ID -> replays strictly events with id > first_cursor, no duplicate IDs.
    let sse_replayed = send(
        &router,
        Method::GET,
        "/api/v1/events",
        None,
        Some(&buyer_a.cookie),
        None,
        &[("Last-Event-ID", &first_cursor.to_string())],
        None,
    )
    .await;
    assert_eq!(sse_replayed.status, StatusCode::OK);
    let ids_replayed: Vec<i64> = sse_replayed
        .text()
        .lines()
        .filter_map(|line| line.strip_prefix("id: "))
        .filter_map(|raw| raw.trim().parse().ok())
        .collect();
    assert!(!ids_replayed.is_empty());
    assert!(ids_replayed.iter().all(|&id| id > first_cursor));
    let unique_ids: BTreeSet<i64> = ids_replayed.iter().copied().collect();
    assert_eq!(unique_ids.len(), ids_replayed.len());

    // Buyer B connecting with Buyer A's Last-Event-ID receives none of Buyer A's events.
    let sse_b = send(
        &router,
        Method::GET,
        "/api/v1/events",
        None,
        Some(&buyer_b.cookie),
        None,
        &[("Last-Event-ID", &first_cursor.to_string())],
        None,
    )
    .await;
    assert_eq!(sse_b.status, StatusCode::OK);
    assert!(
        !sse_b.text().contains("หาเสื้อดำไซซ์ M"),
        "SSE must never leak events across sessions"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn clear_chat_is_owner_scoped_idempotent_preserves_cart_and_does_not_replay_messages(
    pool: PgPool,
) {
    seed(&pool).await;
    let router = test_router(&pool);
    let buyer_a = start_web_session(&router).await;
    let buyer_b = start_web_session(&router).await;
    let tee_variant_id: String =
        sqlx::query_scalar("SELECT id::text FROM variants WHERE sku = 'tee-black-m'")
            .fetch_one(&pool)
            .await
            .unwrap();
    let add_one = send(
        &router,
        Method::POST,
        "/api/v1/cart/items",
        Some(WEB_ORIGIN),
        Some(&buyer_a.cookie),
        Some(&buyer_a.csrf_token),
        &[],
        Some(json!({
            "variant_id": tee_variant_id,
            "quantity": 1,
            "expected_version": 1
        })),
    )
    .await;
    assert_eq!(add_one.status, StatusCode::OK, "{}", add_one.json());
    let cart_before = send(
        &router,
        Method::GET,
        "/api/v1/cart",
        None,
        Some(&buyer_a.cookie),
        None,
        &[],
        None,
    )
    .await;
    assert_eq!(cart_before.status, StatusCode::OK);
    validate_cart_schema(cart_before.json()).unwrap();

    for (buyer, client_message_id, text) in [
        (&buyer_a, "clear-a-1", "หาเสื้อดำไซซ์ M"),
        (&buyer_b, "clear-b-1", "มีโค้ดส่วนลดไหม"),
    ] {
        let posted = send(
            &router,
            Method::POST,
            "/api/v1/chat/messages",
            Some(WEB_ORIGIN),
            Some(&buyer.cookie),
            Some(&buyer.csrf_token),
            &[],
            Some(json!({ "client_message_id": client_message_id, "text": text })),
        )
        .await;
        assert_eq!(posted.status, StatusCode::ACCEPTED, "{}", posted.json());
    }

    let missing_csrf = send(
        &router,
        Method::DELETE,
        "/api/v1/chat/messages",
        Some(WEB_ORIGIN),
        Some(&buyer_a.cookie),
        None,
        &[],
        None,
    )
    .await;
    assert_eq!(missing_csrf.status, StatusCode::FORBIDDEN);
    validate_error_schema(missing_csrf.json()).unwrap();

    let clear_b = send(
        &router,
        Method::DELETE,
        "/api/v1/chat/messages",
        Some(WEB_ORIGIN),
        Some(&buyer_b.cookie),
        Some(&buyer_b.csrf_token),
        &[],
        None,
    )
    .await;
    assert_eq!(clear_b.status, StatusCode::OK, "{}", clear_b.json());
    let cleared = expect_exact_keys(clear_b.json(), &["cleared"], &[]).unwrap();
    assert_eq!(cleared["cleared"], true);

    let history_a = send(
        &router,
        Method::GET,
        "/api/v1/chat/messages",
        None,
        Some(&buyer_a.cookie),
        None,
        &[],
        None,
    )
    .await;
    assert_eq!(history_a.status, StatusCode::OK);
    assert_eq!(history_a.json().as_array().unwrap().len(), 2);
    let history_b = send(
        &router,
        Method::GET,
        "/api/v1/chat/messages",
        None,
        Some(&buyer_b.cookie),
        None,
        &[],
        None,
    )
    .await;
    assert_eq!(history_b.status, StatusCode::OK);
    assert!(history_b.json().as_array().unwrap().is_empty());

    // Repeating a clear is idempotent and does not touch the other session.
    for _ in 0..2 {
        let repeated_b = send(
            &router,
            Method::DELETE,
            "/api/v1/chat/messages",
            Some(WEB_ORIGIN),
            Some(&buyer_b.cookie),
            Some(&buyer_b.csrf_token),
            &[],
            None,
        )
        .await;
        assert_eq!(repeated_b.status, StatusCode::OK);
        assert_eq!(repeated_b.json(), &json!({ "cleared": true }));
    }

    let cursor: i64 = sqlx::query_scalar("SELECT max(sequence) FROM session_events")
        .fetch_one(&pool)
        .await
        .unwrap();
    let clear = || {
        send(
            &router,
            Method::DELETE,
            "/api/v1/chat/messages",
            Some(WEB_ORIGIN),
            Some(&buyer_a.cookie),
            Some(&buyer_a.csrf_token),
            &[],
            None,
        )
    };
    let (first, second) = tokio::join!(clear(), clear());
    for result in [first, second] {
        assert_eq!(result.status, StatusCode::OK);
        assert_eq!(result.json(), &json!({"cleared":true}));
    }

    for buyer in [&buyer_a, &buyer_b] {
        let history = send(
            &router,
            Method::GET,
            "/api/v1/chat/messages",
            None,
            Some(&buyer.cookie),
            None,
            &[],
            None,
        )
        .await;
        assert_eq!(history.status, StatusCode::OK);
        assert!(history.json().as_array().unwrap().is_empty());
    }

    // Session cookie, cart, and quote/order state remain untouched by chat clear.
    let cart_after = send(
        &router,
        Method::GET,
        "/api/v1/cart",
        None,
        Some(&buyer_a.cookie),
        None,
        &[],
        None,
    )
    .await;
    assert_eq!(cart_after.status, StatusCode::OK);
    assert_eq!(cart_after.json(), cart_before.json());
    let leftover_messages: i64 = sqlx::query_scalar("SELECT count(*) FROM chat_messages")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(leftover_messages, 0);
    let leftover_message_events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM session_events
         WHERE kind IN ('message.delta', 'message.completed')",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(leftover_message_events, 0);

    // Replaying from cursor 0 after clear must not resurrect the deleted messages.
    let replay = send(
        &router,
        Method::GET,
        "/api/v1/events",
        None,
        Some(&buyer_a.cookie),
        None,
        &[("Last-Event-ID", "0")],
        None,
    )
    .await;
    assert_eq!(replay.status, StatusCode::OK);
    assert!(!replay.text().contains("event: message."));
    assert!(!replay.text().contains("หาเสื้อดำไซซ์ M"));

    let posted = send(
        &router,
        Method::POST,
        "/api/v1/chat/messages",
        Some(WEB_ORIGIN),
        Some(&buyer_a.cookie),
        Some(&buyer_a.csrf_token),
        &[],
        Some(json!({"client_message_id":"after-clear","text":"confirm"})),
    )
    .await;
    assert_eq!(posted.status, StatusCode::ACCEPTED);
    let after = send(
        &router,
        Method::GET,
        "/api/v1/events",
        None,
        Some(&buyer_a.cookie),
        None,
        &[("Last-Event-ID", &cursor.to_string())],
        None,
    )
    .await;
    assert!(
        after.text().contains("event: message.completed"),
        "{}",
        after.text()
    );
}
