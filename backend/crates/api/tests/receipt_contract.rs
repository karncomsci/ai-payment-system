//! T055 — Receipt PDF & Email contract tests (FR-011, FR-012, E23–E26, SC-006).

use api::{ApiConfig, app_with_mailer};
use application::{
    checkout::PaymentMethod,
    settlement::{
        EvidenceSource, MOCK_MODE, MOCK_PROVIDER, PaymentEvidence, ProviderOutcome,
        apply_payment_evidence,
    },
};
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use infrastructure::{
    mailer::MockReceiptMailer,
    mock_payment::{CreateMockPayment, MockArtifact, MockPaymentProvider},
};
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

const WEB_ORIGIN: &str = "http://127.0.0.1:3100";

async fn seed(pool: &PgPool) {
    sqlx::raw_sql(include_str!("../../../seeds/mock.sql"))
        .execute(pool)
        .await
        .unwrap();
}

async fn create_web_session(app: &axum::Router) -> (String, String) {
    let req = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/sessions")
        .header(header::ORIGIN, WEB_ORIGIN)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("{}"))
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::CREATED);
    let set_cookie = res
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let body = res.into_body().collect().await.unwrap().to_bytes();
    let json: Value = serde_json::from_slice(&body).unwrap();
    let csrf = json["csrf_token"].as_str().unwrap().to_owned();
    (set_cookie, csrf)
}

async fn post_json(
    app: &axum::Router,
    uri: &str,
    cookie: &str,
    csrf: &str,
    payload: Value,
) -> (StatusCode, Value) {
    let req = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header(header::ORIGIN, WEB_ORIGIN)
        .header(header::COOKIE, cookie)
        .header("X-CSRF-Token", csrf)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(payload.to_string()))
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let json: Value = serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({}));
    (status, json)
}

async fn create_web_order(
    pool: &PgPool,
    app: &axum::Router,
    cookie: &str,
    csrf: &str,
) -> (Uuid, Uuid, String, String) {
    let variant_id: Uuid = sqlx::query_scalar("SELECT id FROM variants WHERE sku = 'tee-black-m'")
        .fetch_one(pool)
        .await
        .unwrap();

    let cart_req = Request::builder()
        .method(Method::GET)
        .uri("/api/v1/cart")
        .header(header::COOKIE, cookie)
        .body(Body::empty())
        .unwrap();
    let cart_res = app.clone().oneshot(cart_req).await.unwrap();
    assert_eq!(cart_res.status(), StatusCode::OK);
    let cart_json: Value =
        serde_json::from_slice(&cart_res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let cart_id = cart_json["cart_id"].as_str().unwrap().to_owned();
    let cart_version = cart_json["version"].as_i64().unwrap();

    let (st, cart_upd) = post_json(
        app,
        "/api/v1/cart/items",
        cookie,
        csrf,
        json!({
            "variant_id": variant_id,
            "quantity": 2,
            "expected_version": cart_version
        }),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let cart_version = cart_upd["version"].as_i64().unwrap();

    let (st, addr) = post_json(
        app,
        "/api/v1/addresses",
        cookie,
        csrf,
        json!({
            "cart_id": cart_id,
            "recipient": "Somchai Receipt",
            "phone": "0812345678",
            "address": "99 Sukhumvit Rd, Bangkok",
            "postal_code": "10110"
        }),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let address_ref = addr["address_ref"].as_str().unwrap().to_owned();

    let (st, quote) = post_json(
        app,
        "/api/v1/checkout/quote",
        cookie,
        csrf,
        json!({
            "cart_id": cart_id,
            "cart_version": cart_version,
            "address_ref": address_ref,
            "shipping_option": "STANDARD",
            "coupon": null
        }),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(quote["amount_minor"].as_i64().unwrap(), 21500);
    let quote_id = quote["quote_id"].as_str().unwrap().to_owned();
    let quote_version = quote["version"].as_i64().unwrap();
    let link_action_ref = quote["actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["method"] == "LINK")
        .unwrap()["action_ref"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, confirmed) = post_json(
        app,
        "/api/v1/checkout/confirm",
        cookie,
        csrf,
        json!({
            "quote_id": quote_id,
            "quote_version": quote_version,
            "action_ref": link_action_ref,
            "method": "LINK"
        }),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let order_id = Uuid::parse_str(confirmed["order_id"].as_str().unwrap()).unwrap();

    // Create mock payment attempt so provider_ref + checkout_url exist on the attempt.
    let (attempt_id, merchant_ref, idempotency_key, expires_at): (
        Uuid,
        String,
        Uuid,
        DateTime<Utc>,
    ) = sqlx::query_as(
        "SELECT p.id, i.merchant_ref, i.idempotency_key, min(r.original_deadline)
             FROM payment_attempts p
             JOIN payment_intents i ON i.id = p.intent_id
             JOIN inventory_reservations r ON r.order_id = p.order_id
             WHERE p.order_id = $1
             GROUP BY p.id, i.merchant_ref, i.idempotency_key",
    )
    .bind(order_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let provider =
        MockPaymentProvider::new(pool.clone(), &ApiConfig::mock_default().checkout_origin).unwrap();
    let created = provider
        .create(
            &CreateMockPayment {
                merchant_ref: &merchant_ref,
                idempotency_key,
                order_id,
                method: PaymentMethod::Link,
                amount_minor: 21500,
                currency: "THB",
                expires_at,
            },
            Utc::now(),
        )
        .await
        .unwrap();
    let checkout_url = match created.artifact {
        Some(MockArtifact::Link { checkout_url }) => checkout_url,
        _ => panic!("expected LINK artifact"),
    };
    let artifact = json!({ "checkout_url": checkout_url });
    let provider_ref_str = created.provider_ref.to_string();
    sqlx::query(
        "UPDATE payment_attempts
         SET status = 'PENDING', provider_ref = $2, artifact = $3, expiry = $4,
             verified_at = GREATEST(statement_timestamp(), created_at)
         WHERE id = $1",
    )
    .bind(attempt_id)
    .bind(&provider_ref_str)
    .bind(artifact)
    .bind(created.expires_at)
    .execute(pool)
    .await
    .unwrap();

    (order_id, attempt_id, merchant_ref, provider_ref_str)
}

async fn settle_order_paid(
    pool: &PgPool,
    order_id: Uuid,
    merchant_ref: String,
    provider_ref: String,
) {
    let now = Utc::now();
    apply_payment_evidence(
        pool,
        &PaymentEvidence {
            source: EvidenceSource::Notification,
            event_key: format!("evt-paid-{}", Uuid::new_v4()),
            provider: MOCK_PROVIDER.into(),
            mode: MOCK_MODE.into(),
            merchant_ref,
            provider_ref,
            order_id,
            amount_minor: 21500,
            currency: "THB".into(),
            outcome: ProviderOutcome::Succeeded,
            paid_at: Some(now),
            observed_at: now,
        },
    )
    .await
    .unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn receipt_enforces_auth_ownership_and_paid_status(pool: PgPool) {
    seed(&pool).await;
    let mailer = MockReceiptMailer::new();
    let app = app_with_mailer(pool.clone(), ApiConfig::mock_default(), mailer.clone());

    let (cookie_a, csrf_a) = create_web_session(&app).await;
    let (cookie_b, _csrf_b) = create_web_session(&app).await;
    let (order_id, _, _, _) = create_web_order(&pool, &app, &cookie_a, &csrf_a).await;

    // 1. Unauthenticated -> 401
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri(format!("/api/v1/orders/{order_id}/receipt"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    // 2. Cross-session -> 404
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri(format!("/api/v1/orders/{order_id}/receipt"))
                .header(header::COOKIE, &cookie_b)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);

    // 3. Owner before PAID -> 409 ORDER_NOT_PAID for both PDF and email
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri(format!("/api/v1/orders/{order_id}/receipt"))
                .header(header::COOKIE, &cookie_a)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::CONFLICT);
    let body: Value =
        serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["code"], "ORDER_NOT_PAID");

    let (st, email_body) = post_json(
        &app,
        &format!("/api/v1/orders/{order_id}/receipt/email"),
        &cookie_a,
        &csrf_a,
        json!({ "email": "buyer@example.com", "request_id": "req-unpaid" }),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(email_body["code"], "ORDER_NOT_PAID");
    assert_eq!(mailer.sent_count(), 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn paid_order_pdf_contains_verified_data_and_no_payment_artifacts(pool: PgPool) {
    seed(&pool).await;
    let mailer = MockReceiptMailer::new();
    let app = app_with_mailer(pool.clone(), ApiConfig::mock_default(), mailer);

    let (cookie_a, csrf_a) = create_web_session(&app).await;
    let (order_id, _, merchant_ref, provider_ref) =
        create_web_order(&pool, &app, &cookie_a, &csrf_a).await;
    settle_order_paid(&pool, order_id, merchant_ref, provider_ref).await;

    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri(format!("/api/v1/orders/{order_id}/receipt"))
                .header(header::COOKIE, &cookie_a)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        res.headers().get(header::CONTENT_TYPE).unwrap(),
        "application/pdf"
    );
    assert_eq!(
        res.headers().get(header::CACHE_CONTROL).unwrap(),
        "no-store"
    );

    let pdf_bytes = res.into_body().collect().await.unwrap().to_bytes();
    assert!(pdf_bytes.starts_with(b"%PDF-1.4"));
    let pdf_text = String::from_utf8_lossy(&pdf_bytes);
    assert!(pdf_text.contains(&order_id.to_string()));
    assert!(pdf_text.contains("tee-black-m"));
    assert!(pdf_text.contains("215.00 THB"));
    assert!(pdf_text.contains("-20.00 THB"));
    assert!(pdf_text.contains("35.00 THB"));
    assert!(pdf_text.contains("Somchai Receipt"));
    assert!(pdf_text.contains("10110"));

    // FR-012: Receipt MUST NOT include payment URLs or QR payloads.
    assert!(!pdf_text.contains("checkout_url"));
    assert!(!pdf_text.contains("mock/checkout"));
    assert!(!pdf_text.contains("qr_ref"));
    assert!(!pdf_text.contains("promptpay"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn receipt_email_validates_deduplicates_handles_failure_and_never_stores_email(pool: PgPool) {
    seed(&pool).await;
    let mailer = MockReceiptMailer::new();
    let app = app_with_mailer(pool.clone(), ApiConfig::mock_default(), mailer.clone());

    let (cookie_a, csrf_a) = create_web_session(&app).await;
    let (order_id, _, merchant_ref, provider_ref) =
        create_web_order(&pool, &app, &cookie_a, &csrf_a).await;
    settle_order_paid(&pool, order_id, merchant_ref, provider_ref).await;

    // 1. Invalid email -> 400 INVALID_EMAIL
    let (st, err) = post_json(
        &app,
        &format!("/api/v1/orders/{order_id}/receipt/email"),
        &cookie_a,
        &csrf_a,
        json!({ "email": "not-an-email", "request_id": "req-bad" }),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(err["code"], "INVALID_EMAIL");
    assert_eq!(mailer.sent_count(), 0);

    // 2. Valid email -> 200 sent once; duplicate request_id -> 200 deduplicated without resending (E26)
    let secret_email = "buyer-never-store@example.com";
    let (st1, res1) = post_json(
        &app,
        &format!("/api/v1/orders/{order_id}/receipt/email"),
        &cookie_a,
        &csrf_a,
        json!({ "email": secret_email, "request_id": "req-dup-1" }),
    )
    .await;
    assert_eq!(st1, StatusCode::OK);
    assert_eq!(res1["sent"], true);
    assert_eq!(res1["deduplicated"], false);
    assert_eq!(mailer.sent_count(), 1);

    let (st2, res2) = post_json(
        &app,
        &format!("/api/v1/orders/{order_id}/receipt/email"),
        &cookie_a,
        &csrf_a,
        json!({ "email": secret_email, "request_id": "req-dup-1" }),
    )
    .await;
    assert_eq!(st2, StatusCode::OK);
    assert_eq!(res2["sent"], true);
    assert_eq!(res2["deduplicated"], true);
    assert_eq!(mailer.sent_count(), 1);

    // 3. Privacy invariant (FR-011 / E24): recipient email MUST NOT appear anywhere in PostgreSQL.
    let audit_hits: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM audit_logs WHERE details::text ILIKE $1")
            .bind(format!("%{secret_email}%"))
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(audit_hits, 0);

    let outbox_hits: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM outbox_jobs WHERE payload::text ILIKE $1")
            .bind(format!("%{secret_email}%"))
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(outbox_hits, 0);

    // 4. Mailer failure -> 502 EMAIL_SEND_FAILED with NO auto-retry (E25), and PDF download still works.
    mailer.set_fail_next(true);
    let (st_fail, fail_body) = post_json(
        &app,
        &format!("/api/v1/orders/{order_id}/receipt/email"),
        &cookie_a,
        &csrf_a,
        json!({ "email": secret_email, "request_id": "req-fail-1" }),
    )
    .await;
    assert_eq!(st_fail, StatusCode::BAD_GATEWAY);
    assert_eq!(fail_body["code"], "EMAIL_SEND_FAILED");
    assert_eq!(mailer.sent_count(), 1);

    let pdf_res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri(format!("/api/v1/orders/{order_id}/receipt"))
                .header(header::COOKIE, &cookie_a)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(pdf_res.status(), StatusCode::OK);
}
