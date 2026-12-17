//! T039 / T042 — Contract tests for `formSession`, `address` (LINE form grant), and
//! `resolveLineMockCheckout` (FR-003, FR-004, L2, E05, E08).

use std::time::{Duration as StdDuration, SystemTime};

use api::{
    ApiConfig, app,
    line_form::{issue_line_form_grant, sign_test_line_id_token},
};
use application::{
    cart::update_cart_item,
    checkout::{ConfirmCheckout, PaymentMethod, confirm_checkout, issue_checkout_action},
    identity::{ChannelBinding, Session, VerifiedIdentity},
    quote::{QuoteRequest, create_quote},
};
use axum::body::Body;
use chrono::{Duration, Utc};
use http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use infrastructure::mock_payment::{CreateMockPayment, MockPaymentProvider};
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

const WEB_ORIGIN: &str = "http://127.0.0.1:3100";
const LINE_USER_A: &str = "Uaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const LINE_USER_B: &str = "Ubbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

async fn seed(pool: &PgPool) {
    sqlx::raw_sql(include_str!("../../../seeds/mock.sql"))
        .execute(pool)
        .await
        .unwrap();
}

async fn setup_line_cart(pool: &PgPool, user_id: &str) -> (Uuid, Uuid, Uuid, i64) {
    let dest = ApiConfig::mock_default().line.destination;
    let owner = Uuid::new_v4();
    let session_id: Uuid = sqlx::query_scalar(
        "INSERT INTO sessions (owner_id, channel, line_destination, line_user_id, expires_at)
         VALUES ($1, 'LINE', $2, $3, now() + interval '1 hour') RETURNING id",
    )
    .bind(owner)
    .bind(&dest)
    .bind(user_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let cart_id: Uuid = sqlx::query_scalar(
        "INSERT INTO carts (session_id, owner_id, channel) VALUES ($1, $2, 'LINE') RETURNING id",
    )
    .bind(session_id)
    .bind(owner)
    .fetch_one(pool)
    .await
    .unwrap();
    let variant_id: Uuid = sqlx::query_scalar("SELECT id FROM variants WHERE sku = 'tee-black-m'")
        .fetch_one(pool)
        .await
        .unwrap();

    let s_str = session_id.to_string();
    let o_str = owner.to_string();
    let now = SystemTime::now();
    let binding = ChannelBinding::Line {
        destination: &dest,
        user_id,
    };
    let principal = Session {
        id: &s_str,
        owner_id: &o_str,
        binding,
        expires_at: now + StdDuration::from_secs(600),
    }
    .authorize(
        VerifiedIdentity {
            session_id: &s_str,
            binding,
        },
        now,
    )
    .unwrap();

    let v2 = update_cart_item(pool, &principal, cart_id, variant_id, 2, 1)
        .await
        .unwrap();
    (session_id, owner, cart_id, v2)
}

fn id_token_for(sub: &str, aud: Option<&str>, exp_offset_secs: i64) -> String {
    let cfg = ApiConfig::mock_default().line;
    sign_test_line_id_token(
        &cfg.id_token_secret,
        &cfg.id_token_issuer,
        aud.unwrap_or(&cfg.login_channel_id),
        sub,
        Utc::now().timestamp() + exp_offset_secs,
    )
}

#[allow(clippy::too_many_arguments)]
async fn send_json(
    router: &axum::Router,
    method: Method,
    uri: &str,
    origin: Option<&str>,
    cookie: Option<&str>,
    csrf: Option<&str>,
    bearer: Option<&str>,
    payload: Value,
) -> (StatusCode, http::HeaderMap, Value) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(o) = origin {
        builder = builder.header(header::ORIGIN, o);
    }
    if let Some(c) = cookie {
        builder = builder.header(header::COOKIE, c);
    }
    if let Some(t) = csrf {
        builder = builder.header("X-CSRF-Token", t);
    }
    if let Some(b) = bearer {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {b}"));
    }
    let response = router
        .clone()
        .oneshot(
            builder
                .body(Body::from(serde_json::to_vec(&payload).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let json = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, headers, json)
}

#[sqlx::test(migrations = "../../migrations")]
async fn form_session_and_address_enforce_id_token_one_time_grant_cart_id_and_version(
    pool: PgPool,
) {
    seed(&pool).await;
    let router = app(pool.clone(), ApiConfig::mock_default());
    let (_sess_a, owner_a, cart_a, ver_a) = setup_line_cart(&pool, LINE_USER_A).await;
    let (_sess_b, _owner_b, cart_b, _ver_b) = setup_line_cart(&pool, LINE_USER_B).await;

    let grant = issue_line_form_grant(&pool, cart_a, ver_a, owner_a, 10)
        .await
        .unwrap();

    // 1. Grant URL alone (empty id_token) -> 400
    let (status, _, _) = send_json(
        &router,
        Method::POST,
        "/api/v1/line/form-session",
        Some(WEB_ORIGIN),
        None,
        None,
        None,
        json!({ "grant": grant, "id_token": "" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // 2. Wrong audience -> 401
    let bad_aud = id_token_for(LINE_USER_A, Some("9999999999"), 300);
    let (status, _, _) = send_json(
        &router,
        Method::POST,
        "/api/v1/line/form-session",
        Some(WEB_ORIGIN),
        None,
        None,
        None,
        json!({ "grant": grant, "id_token": bad_aud }),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 3. Expired ID token -> 401
    let expired_tok = id_token_for(LINE_USER_A, None, -10);
    let (status, _, _) = send_json(
        &router,
        Method::POST,
        "/api/v1/line/form-session",
        Some(WEB_ORIGIN),
        None,
        None,
        None,
        json!({ "grant": grant, "id_token": expired_tok }),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 4. Different LINE user (`sub` = LINE_USER_B) -> 403
    let other_user_tok = id_token_for(LINE_USER_B, None, 300);
    let (status, _, _) = send_json(
        &router,
        Method::POST,
        "/api/v1/line/form-session",
        Some(WEB_ORIGIN),
        None,
        None,
        None,
        json!({ "grant": grant, "id_token": other_user_tok }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 5. Valid owner redeems grant ONCE -> 201 with cart_id + csrf_token + restricted cookie
    let owner_tok = id_token_for(LINE_USER_A, None, 300);
    let (status, headers, body) = send_json(
        &router,
        Method::POST,
        "/api/v1/line/form-session",
        Some(WEB_ORIGIN),
        None,
        None,
        None,
        json!({ "grant": grant, "id_token": owner_tok }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(body["cart_id"], cart_a.to_string());
    let csrf = body["csrf_token"].as_str().unwrap().to_owned();
    let cookie = headers
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();

    // 6. Reusing the same grant a second time -> 410 GONE
    let (status, _, _) = send_json(
        &router,
        Method::POST,
        "/api/v1/line/form-session",
        Some(WEB_ORIGIN),
        None,
        None,
        None,
        json!({ "grant": grant, "id_token": owner_tok }),
    )
    .await;
    assert_eq!(status, StatusCode::GONE);

    // 7. Swapped cart_id (cart_b instead of cart_a) on POST /addresses -> 403 FORBIDDEN
    let (status, _, _) = send_json(
        &router,
        Method::POST,
        "/api/v1/addresses",
        Some(WEB_ORIGIN),
        Some(&cookie),
        Some(&csrf),
        None,
        json!({
            "cart_id": cart_b.to_string(),
            "recipient": "สมชาย",
            "phone": "0812345678",
            "address": "123 สุขุมวิท",
            "postal_code": "10110"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 8. Restricted form cookie cannot access regular WEB endpoints (e.g. GET /api/v1/cart -> 401)
    let web_cart_res = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/api/v1/cart")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(web_cart_res.status(), StatusCode::UNAUTHORIZED);

    // 9. Valid address submission on bound cart_a -> 201 { address_ref }
    let (status, _, body) = send_json(
        &router,
        Method::POST,
        "/api/v1/addresses",
        Some(WEB_ORIGIN),
        Some(&cookie),
        Some(&csrf),
        None,
        json!({
            "cart_id": cart_a.to_string(),
            "recipient": "สมชาย ใจดี",
            "phone": "0812345678",
            "address": "123 สุขุมวิท",
            "postal_code": "10110"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert!(body["address_ref"].as_str().is_some_and(|s| !s.is_empty()));

    // 10. If cart version changes after grant was bound -> 409 STALE_CART
    sqlx::query("UPDATE carts SET version = version + 1 WHERE id = $1")
        .bind(cart_a)
        .execute(&pool)
        .await
        .unwrap();
    let (status, _, body) = send_json(
        &router,
        Method::POST,
        "/api/v1/addresses",
        Some(WEB_ORIGIN),
        Some(&cookie),
        Some(&csrf),
        None,
        json!({
            "cart_id": cart_a.to_string(),
            "recipient": "สมชาย ใจดี",
            "phone": "0812345678",
            "address": "123 สุขุมวิท",
            "postal_code": "10110"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "STALE_CART");
}

#[sqlx::test(migrations = "../../migrations")]
async fn resolve_line_mock_checkout_allows_owner_after_grant_used_and_blocks_others(pool: PgPool) {
    seed(&pool).await;
    let config = ApiConfig::mock_default();
    let router = app(pool.clone(), config.clone());
    let (sess_a, owner_a, cart_a, ver_a) = setup_line_cart(&pool, LINE_USER_A).await;

    // Issue and consume the one-time form grant first.
    let grant = issue_line_form_grant(&pool, cart_a, ver_a, owner_a, 10)
        .await
        .unwrap();
    let tok_a = id_token_for(LINE_USER_A, None, 300);
    let (status, headers, body) = send_json(
        &router,
        Method::POST,
        "/api/v1/line/form-session",
        Some(WEB_ORIGIN),
        None,
        None,
        None,
        json!({ "grant": grant, "id_token": tok_a }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let csrf = body["csrf_token"].as_str().unwrap().to_owned();
    let cookie = headers
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();

    let (status, _, addr_body) = send_json(
        &router,
        Method::POST,
        "/api/v1/addresses",
        Some(WEB_ORIGIN),
        Some(&cookie),
        Some(&csrf),
        None,
        json!({
            "cart_id": cart_a.to_string(),
            "recipient": "ลูกค้า LINE",
            "phone": "0812345678",
            "address": "123 สุขุมวิท",
            "postal_code": "10110"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let address_id = Uuid::parse_str(addr_body["address_ref"].as_str().unwrap()).unwrap();

    // Create quote + confirm LINK order + persist PENDING provider link.
    let s_str = sess_a.to_string();
    let o_str = owner_a.to_string();
    let now = SystemTime::now();
    let binding = ChannelBinding::Line {
        destination: &config.line.destination,
        user_id: LINE_USER_A,
    };
    let principal = Session {
        id: &s_str,
        owner_id: &o_str,
        binding,
        expires_at: now + StdDuration::from_secs(600),
    }
    .authorize(
        VerifiedIdentity {
            session_id: &s_str,
            binding,
        },
        now,
    )
    .unwrap();

    let quote = create_quote(
        &pool,
        &principal,
        QuoteRequest {
            cart_id: cart_a,
            cart_version: ver_a,
            address_id,
            shipping_option: "STANDARD",
            coupon: None,
        },
        10,
    )
    .await
    .unwrap();
    let action_ref = issue_checkout_action(
        &pool,
        &principal,
        quote.quote_id,
        quote.version,
        PaymentMethod::Link,
    )
    .await
    .unwrap();
    let confirmed = confirm_checkout(
        &pool,
        &principal,
        ConfirmCheckout {
            quote_id: quote.quote_id,
            quote_version: quote.version,
            action_ref,
            method: PaymentMethod::Link,
        },
        15,
    )
    .await
    .unwrap();

    let (attempt_id, merchant_ref, expires_at): (Uuid, String, chrono::DateTime<Utc>) =
        sqlx::query_as(
            "SELECT p.id, i.merchant_ref, min(r.original_deadline)
             FROM payment_intents i
             JOIN payment_attempts p ON p.intent_id = i.id
             JOIN inventory_reservations r ON r.order_id = i.order_id
             WHERE i.id = $1
             GROUP BY p.id, i.merchant_ref",
        )
        .bind(confirmed.payment_intent_id)
        .fetch_one(&pool)
        .await
        .unwrap();

    let provider = MockPaymentProvider::new(pool.clone(), &config.checkout_origin).unwrap();
    let created = provider
        .create(
            &CreateMockPayment {
                merchant_ref: &merchant_ref,
                idempotency_key: confirmed.idempotency_key,
                order_id: confirmed.order_id,
                amount_minor: 21_500,
                currency: "THB",
                method: PaymentMethod::Link,
                expires_at,
            },
            Utc::now(),
        )
        .await
        .unwrap();
    let checkout_url = match created.artifact {
        Some(infrastructure::mock_payment::MockArtifact::Link { checkout_url }) => checkout_url,
        _ => panic!("expected LINK artifact"),
    };
    sqlx::query(
        "UPDATE payment_attempts
         SET status = 'PENDING', provider_ref = $1, artifact = $2, expiry = $3,
             verified_at = GREATEST(statement_timestamp(), created_at)
         WHERE id = $4",
    )
    .bind(created.provider_ref.to_string())
    .bind(json!({ "checkout_url": checkout_url }))
    .bind(expires_at)
    .bind(attempt_id)
    .execute(&pool)
    .await
    .unwrap();

    // 1. Owner opens mock checkout AFTER grant was already used -> 200 PENDING LINK
    let (status, _, body) = send_json(
        &router,
        Method::POST,
        "/api/v1/line/mock-checkout",
        Some(WEB_ORIGIN),
        None,
        None,
        Some(&tok_a),
        json!({ "checkout_ref": created.provider_ref.to_string() }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["order_id"], confirmed.order_id.to_string());
    assert_eq!(body["status"], "PENDING");
    assert_eq!(body["method"], "LINK");
    assert_eq!(body["amount_minor"], 21_500);
    assert_eq!(body["checkout_url"], checkout_url);

    // 2. Another LINE user (LINE_USER_B) trying the exact same checkout_ref -> 404, no data leaked
    let tok_b = id_token_for(LINE_USER_B, None, 300);
    let (status, _, body) = send_json(
        &router,
        Method::POST,
        "/api/v1/line/mock-checkout",
        Some(WEB_ORIGIN),
        None,
        None,
        Some(&tok_b),
        json!({ "checkout_ref": created.provider_ref.to_string() }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(body.get("checkout_url").is_none());
    assert!(body.get("order_id").is_none());

    // 3. Missing Bearer token -> 401
    let (status, _, _) = send_json(
        &router,
        Method::POST,
        "/api/v1/line/mock-checkout",
        Some(WEB_ORIGIN),
        None,
        None,
        None,
        json!({ "checkout_ref": created.provider_ref.to_string() }),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 4. Expired link -> 404
    sqlx::query(
        "UPDATE payment_attempts SET expiry = created_at + interval '1 millisecond' WHERE id = $1",
    )
    .bind(attempt_id)
    .execute(&pool)
    .await
    .unwrap();
    let _ = Duration::seconds(1);
    let (status, _, _) = send_json(
        &router,
        Method::POST,
        "/api/v1/line/mock-checkout",
        Some(WEB_ORIGIN),
        None,
        None,
        Some(&tok_a),
        json!({ "checkout_ref": created.provider_ref.to_string() }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
