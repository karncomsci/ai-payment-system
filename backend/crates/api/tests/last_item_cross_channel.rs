//! T050 — Cross-channel last-item contention tests (FR-005, FR-006, SC-002, E01).
//!
//! Sets stock to 1, gives both a Website buyer and a LINE buyer valid quotes & actions,
//! and races Website HTTP `POST /api/v1/checkout/confirm` against a signed LINE webhook
//! postback processed by `worker::line_inbox` + `worker::line_chat`.
//! Verifies both Website `LINK` and `PROMPTPAY_QR` and explicitly swaps winners.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration as StdDuration, SystemTime},
};

use api::{ApiConfig, app, line_webhook::sign_line_body};
use application::{
    cart::update_cart_item,
    checkout::{PaymentMethod, issue_checkout_action},
    identity::{ChannelBinding, Session, VerifiedIdentity},
    quote::{QuoteRequest, create_quote},
};
use axum::body::Body;
use chrono::Duration;
use http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::{ConnectOptions, PgPool};
use tokio::sync::Barrier;
use tower::ServiceExt;
use uuid::Uuid;
use worker::{
    create_payment::{
        CreatePaymentConfig, CreatePaymentOutcome, McpPaymentGateway,
        process_next_create_payment_job,
    },
    line_chat::{LineChatOutcome, handle_line_event},
    line_inbox::{LineInboxOutcome, process_next_line_inbox_job},
};

const WEB_ORIGIN: &str = "http://127.0.0.1:3100";
const CHECKOUT_ORIGIN: &str = "https://mock-shop.example.invalid";
const LINE_USER: &str = "Uaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

struct WebQuoteReady {
    cookie: String,
    csrf: String,
    quote_id: String,
    quote_version: i64,
    link_action_ref: String,
    qr_action_ref: String,
}

async fn seed_with_one_item(pool: &PgPool) -> Uuid {
    sqlx::raw_sql(include_str!("../../../seeds/mock.sql"))
        .execute(pool)
        .await
        .unwrap();
    let variant_id: Uuid = sqlx::query_scalar("SELECT id FROM variants WHERE sku = 'tee-black-m'")
        .fetch_one(pool)
        .await
        .unwrap();
    sqlx::query("UPDATE inventory SET available = 1, reserved = 0, sold = 0 WHERE variant_id = $1")
        .bind(variant_id)
        .execute(pool)
        .await
        .unwrap();
    variant_id
}

async fn send_web(
    router: &axum::Router,
    method: Method,
    uri: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    payload: Option<Value>,
) -> (StatusCode, http::HeaderMap, Value) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::ORIGIN, WEB_ORIGIN);
    if let Some(c) = cookie {
        builder = builder.header(header::COOKIE, c);
    }
    if let Some(t) = csrf {
        builder = builder.header("X-CSRF-Token", t);
    }
    let body = if let Some(val) = payload {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
        Body::from(serde_json::to_vec(&val).unwrap())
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
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let json = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, headers, json)
}

async fn prepare_web_quote(router: &axum::Router, variant_id: Uuid) -> WebQuoteReady {
    let (status, headers, sess_body) = send_web(
        router,
        Method::POST,
        "/api/v1/sessions",
        None,
        None,
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let csrf = sess_body["csrf_token"].as_str().unwrap().to_owned();
    let cookie = headers
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();

    let (status, _, cart_body) = send_web(
        router,
        Method::GET,
        "/api/v1/cart",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let cart_id = cart_body["cart_id"].as_str().unwrap().to_owned();
    let v1 = cart_body["version"].as_i64().unwrap();

    let (status, _, updated) = send_web(
        router,
        Method::POST,
        "/api/v1/cart/items",
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "variant_id": variant_id.to_string(),
            "quantity": 1,
            "expected_version": v1
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let v2 = updated["version"].as_i64().unwrap();

    let (status, _, addr) = send_web(
        router,
        Method::POST,
        "/api/v1/addresses",
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "cart_id": cart_id,
            "recipient": "Web Buyer",
            "phone": "0810000001",
            "address": "1 Bangkok Rd",
            "postal_code": "10110"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let address_ref = addr["address_ref"].as_str().unwrap().to_owned();

    let (status, _, quote) = send_web(
        router,
        Method::POST,
        "/api/v1/checkout/quote",
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "cart_id": cart_id,
            "cart_version": v2,
            "address_ref": address_ref,
            "shipping_option": "STANDARD"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let actions = quote["actions"].as_array().unwrap();
    let link_action_ref = actions.iter().find(|a| a["method"] == "LINK").unwrap()["action_ref"]
        .as_str()
        .unwrap()
        .to_owned();
    let qr_action_ref = actions
        .iter()
        .find(|a| a["method"] == "PROMPTPAY_QR")
        .unwrap()["action_ref"]
        .as_str()
        .unwrap()
        .to_owned();

    WebQuoteReady {
        cookie,
        csrf,
        quote_id: quote["quote_id"].as_str().unwrap().to_owned(),
        quote_version: quote["version"].as_i64().unwrap(),
        link_action_ref,
        qr_action_ref,
    }
}

async fn prepare_signed_line_postback(
    pool: &PgPool,
    router: &axum::Router,
    variant_id: Uuid,
    event_id: &str,
) {
    let config = ApiConfig::mock_default();
    let owner = Uuid::new_v4();
    let session_id: Uuid = sqlx::query_scalar(
        "INSERT INTO sessions (owner_id, channel, line_destination, line_user_id, expires_at)
         VALUES ($1, 'LINE', $2, $3, now() + interval '1 hour') RETURNING id",
    )
    .bind(owner)
    .bind(&config.line.destination)
    .bind(LINE_USER)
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
    let address_id: Uuid = sqlx::query_scalar(
        "INSERT INTO addresses
            (cart_id, owner_id, recipient, phone, address_line, postal_code, service_area)
         VALUES ($1, $2, 'LINE Buyer', '0810000002', '2 Bangkok Rd', '10110', 'bangkok')
         RETURNING id",
    )
    .bind(cart_id)
    .bind(owner)
    .fetch_one(pool)
    .await
    .unwrap();

    let s_str = session_id.to_string();
    let o_str = owner.to_string();
    let now = SystemTime::now();
    let binding = ChannelBinding::Line {
        destination: &config.line.destination,
        user_id: LINE_USER,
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

    let v2 = update_cart_item(pool, &principal, cart_id, variant_id, 1, 1)
        .await
        .unwrap();
    let quote = create_quote(
        pool,
        &principal,
        QuoteRequest {
            cart_id,
            cart_version: v2,
            address_id,
            shipping_option: "STANDARD",
            coupon: None,
        },
        10,
    )
    .await
    .unwrap();
    let action_ref = issue_checkout_action(
        pool,
        &principal,
        quote.quote_id,
        quote.version,
        PaymentMethod::Link,
    )
    .await
    .unwrap();

    // Deliver signed LINE webhook postback into line_inbox.
    let raw_body = serde_json::to_vec(&json!({
        "destination": config.line.destination,
        "events": [{
            "type": "postback",
            "webhookEventId": event_id,
            "timestamp": 1765872000000_i64,
            "replyToken": format!("reply-{event_id}"),
            "source": { "type": "user", "userId": LINE_USER },
            "postback": { "data": format!("action_ref={action_ref}") }
        }]
    }))
    .unwrap();
    let sig = sign_line_body(&config.line.channel_secret, &raw_body);
    let resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/line/webhook")
                .header(header::CONTENT_TYPE, "application/json")
                .header("X-Line-Signature", sig)
                .body(Body::from(raw_body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
}

fn mcp_server_bin() -> PathBuf {
    let mut path = std::env::current_exe().unwrap();
    path.pop();
    if path.ends_with("deps") {
        path.pop();
    }
    path.push(format!("mcp-server{}", std::env::consts::EXE_SUFFIX));
    path
}

async fn assert_single_winner_invariants(pool: &PgPool, variant_id: Uuid) {
    let db_url = pool.connect_options().to_url_lossy().to_string();
    let gateway =
        McpPaymentGateway::new(pool.clone(), mcp_server_bin(), db_url, CHECKOUT_ORIGIN).unwrap();
    let created =
        process_next_create_payment_job(pool, &gateway, &CreatePaymentConfig::new(CHECKOUT_ORIGIN))
            .await
            .unwrap();
    assert!(matches!(created, CreatePaymentOutcome::Recorded { .. }));
    assert_eq!(
        process_next_create_payment_job(pool, &gateway, &CreatePaymentConfig::new(CHECKOUT_ORIGIN))
            .await
            .unwrap(),
        CreatePaymentOutcome::NoJob
    );

    let totals: (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM orders),
                (SELECT count(*) FROM inventory_reservations),
                (SELECT count(*) FROM payment_intents),
                (SELECT count(*) FROM mock_provider_payments)",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(totals, (1, 1, 1, 1));

    let inv: (i32, i32, i32) =
        sqlx::query_as("SELECT available, reserved, sold FROM inventory WHERE variant_id = $1")
            .bind(variant_id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(inv, (0, 1, 0));
}

#[sqlx::test(migrations = "../../migrations")]
async fn concurrent_web_link_and_signed_line_postback_yield_exactly_one_winner(pool: PgPool) {
    let variant_id = seed_with_one_item(&pool).await;
    let router = app(pool.clone(), ApiConfig::mock_default());
    let web = prepare_web_quote(&router, variant_id).await;
    prepare_signed_line_postback(&pool, &router, variant_id, "evt-race-link-1").await;

    let barrier = Barrier::new(2);
    let line_outcome: Arc<Mutex<Option<LineChatOutcome>>> = Arc::new(Mutex::new(None));
    let line_capture = line_outcome.clone();
    let pool_h = pool.clone();

    let (web_res, line_job) = tokio::join!(
        async {
            barrier.wait().await;
            send_web(
                &router,
                Method::POST,
                "/api/v1/checkout/confirm",
                Some(&web.cookie),
                Some(&web.csrf),
                Some(json!({
                    "quote_id": web.quote_id,
                    "quote_version": web.quote_version,
                    "action_ref": web.link_action_ref,
                    "method": "LINK"
                })),
            )
            .await
        },
        async {
            barrier.wait().await;
            process_next_line_inbox_job(
                &pool,
                Duration::minutes(2),
                Duration::seconds(5),
                3,
                move |ctx| async move {
                    let res = handle_line_event(&pool_h, &ctx).await?;
                    *line_capture.lock().unwrap() = Some(res);
                    Ok(())
                },
            )
            .await
            .unwrap()
        }
    );
    assert!(matches!(line_job, LineInboxOutcome::Processed { .. }));

    let web_won = web_res.0 == StatusCode::OK;
    let line_won = matches!(
        *line_outcome.lock().unwrap(),
        Some(LineChatOutcome::OrderConfirmed { .. })
    );
    assert_ne!(
        web_won, line_won,
        "exactly one channel must win the last item"
    );
    if !web_won {
        assert_eq!(web_res.0, StatusCode::CONFLICT);
        assert_eq!(web_res.2["code"], "OUT_OF_STOCK");
    }
    if !line_won {
        assert_eq!(
            *line_outcome.lock().unwrap(),
            Some(LineChatOutcome::Rejected {
                reason: "out of stock"
            })
        );
    }

    assert_single_winner_invariants(&pool, variant_id).await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn web_qr_wins_then_line_loses_out_of_stock(pool: PgPool) {
    let variant_id = seed_with_one_item(&pool).await;
    let router = app(pool.clone(), ApiConfig::mock_default());
    let web = prepare_web_quote(&router, variant_id).await;
    prepare_signed_line_postback(&pool, &router, variant_id, "evt-web-qr-first").await;

    // Web PromptPay QR wins first.
    let (status, _, _) = send_web(
        &router,
        Method::POST,
        "/api/v1/checkout/confirm",
        Some(&web.cookie),
        Some(&web.csrf),
        Some(json!({
            "quote_id": web.quote_id,
            "quote_version": web.quote_version,
            "action_ref": web.qr_action_ref,
            "method": "PROMPTPAY_QR"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // LINE signed postback loses with OutOfStock.
    let line_outcome = Arc::new(Mutex::new(None));
    let capture = line_outcome.clone();
    let pool_h = pool.clone();
    process_next_line_inbox_job(
        &pool,
        Duration::minutes(2),
        Duration::seconds(5),
        3,
        move |ctx| async move {
            let res = handle_line_event(&pool_h, &ctx).await?;
            *capture.lock().unwrap() = Some(res);
            Ok(())
        },
    )
    .await
    .unwrap();
    assert_eq!(
        *line_outcome.lock().unwrap(),
        Some(LineChatOutcome::Rejected {
            reason: "out of stock"
        })
    );

    assert_single_winner_invariants(&pool, variant_id).await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn line_link_wins_then_web_qr_loses_out_of_stock(pool: PgPool) {
    let variant_id = seed_with_one_item(&pool).await;
    let router = app(pool.clone(), ApiConfig::mock_default());
    let web = prepare_web_quote(&router, variant_id).await;
    prepare_signed_line_postback(&pool, &router, variant_id, "evt-line-first").await;

    // Signed LINE postback wins first.
    let line_outcome = Arc::new(Mutex::new(None));
    let capture = line_outcome.clone();
    let pool_h = pool.clone();
    process_next_line_inbox_job(
        &pool,
        Duration::minutes(2),
        Duration::seconds(5),
        3,
        move |ctx| async move {
            let res = handle_line_event(&pool_h, &ctx).await?;
            *capture.lock().unwrap() = Some(res);
            Ok(())
        },
    )
    .await
    .unwrap();
    assert!(matches!(
        *line_outcome.lock().unwrap(),
        Some(LineChatOutcome::OrderConfirmed { .. })
    ));

    // Web PromptPay QR loses with 409 OUT_OF_STOCK.
    let (status, _, body) = send_web(
        &router,
        Method::POST,
        "/api/v1/checkout/confirm",
        Some(&web.cookie),
        Some(&web.csrf),
        Some(json!({
            "quote_id": web.quote_id,
            "quote_version": web.quote_version,
            "action_ref": web.qr_action_ref,
            "method": "PROMPTPAY_QR"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "OUT_OF_STOCK");

    assert_single_winner_invariants(&pool, variant_id).await;
}
