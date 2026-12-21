//! Last-item contention tests across Website `LINK` and `PROMPTPAY_QR` checkouts.
//!
//! Sets stock to 1, gives two independent Website buyers valid quotes & actions,
//! and races HTTP `POST /api/v1/checkout/confirm` between `LINK` and `PROMPTPAY_QR`.
//! Verifies exactly one buyer wins, inventory is conserved `(0, 1, 0)`, and the
//! winning order completes MCP payment creation cleanly.

use std::path::PathBuf;

use api::{ApiConfig, app};
use axum::body::Body;
use http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::{ConnectOptions, PgPool};
use tokio::sync::Barrier;
use tower::ServiceExt;
use uuid::Uuid;
use worker::create_payment::{
    CreatePaymentConfig, CreatePaymentOutcome, McpPaymentGateway, process_next_create_payment_job,
};

const WEB_ORIGIN: &str = "http://127.0.0.1:3100";
const CHECKOUT_ORIGIN: &str = "https://mock-shop.example.invalid";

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

    let (status, _, cart) = send_web(
        router,
        Method::POST,
        "/api/v1/cart/items",
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "variant_id": variant_id,
            "quantity": 1,
            "expected_version": 1,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let cart_id = cart["cart_id"].as_str().unwrap().to_owned();
    let cart_version = cart["version"].as_i64().unwrap();

    let (status, _, addr) = send_web(
        router,
        Method::POST,
        "/api/v1/addresses",
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "cart_id": cart_id,
            "recipient": "Web Buyer",
            "phone": "0812345678",
            "address": "123 Sukhumvit Rd",
            "postal_code": "10110",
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
            "cart_version": cart_version,
            "address_ref": address_ref,
            "shipping_option": "STANDARD",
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

fn mcp_server_bin() -> PathBuf {
    let mut path = std::env::current_exe().unwrap();
    path.pop();
    if path.ends_with("deps") {
        path.pop();
    }
    path.push(format!("mcp-server{}", std::env::consts::EXE_SUFFIX));
    assert!(
        path.exists(),
        "mcp-server binary must exist at {}",
        path.display()
    );
    path
}

#[sqlx::test(migrations = "../../migrations")]
async fn concurrent_web_link_and_qr_confirm_last_item_exactly_once(pool: PgPool) {
    let variant_id = seed_with_one_item(&pool).await;
    let router = app(pool.clone(), ApiConfig::mock_default());

    let buyer_a = prepare_web_quote(&router, variant_id).await;
    let buyer_b = prepare_web_quote(&router, variant_id).await;

    let barrier = Barrier::new(2);
    let (res_a, res_b) = tokio::join!(
        async {
            barrier.wait().await;
            send_web(
                &router,
                Method::POST,
                "/api/v1/checkout/confirm",
                Some(&buyer_a.cookie),
                Some(&buyer_a.csrf),
                Some(json!({
                    "quote_id": buyer_a.quote_id,
                    "quote_version": buyer_a.quote_version,
                    "action_ref": buyer_a.link_action_ref,
                    "method": "LINK",
                })),
            )
            .await
        },
        async {
            barrier.wait().await;
            send_web(
                &router,
                Method::POST,
                "/api/v1/checkout/confirm",
                Some(&buyer_b.cookie),
                Some(&buyer_b.csrf),
                Some(json!({
                    "quote_id": buyer_b.quote_id,
                    "quote_version": buyer_b.quote_version,
                    "action_ref": buyer_b.qr_action_ref,
                    "method": "PROMPTPAY_QR",
                })),
            )
            .await
        },
    );

    let outcomes = [res_a.0, res_b.0];
    let wins = outcomes.iter().filter(|s| **s == StatusCode::OK).count();
    let conflicts = outcomes
        .iter()
        .filter(|s| **s == StatusCode::CONFLICT)
        .count();
    assert_eq!((wins, conflicts), (1, 1), "outcomes={outcomes:?}");

    let inv: (i32, i32, i32) =
        sqlx::query_as("SELECT available, reserved, sold FROM inventory WHERE variant_id = $1")
            .bind(variant_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(inv, (0, 1, 0));

    let order_count: i64 = sqlx::query_scalar("SELECT count(*) FROM orders")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(order_count, 1);

    let db_url = pool.connect_options().to_url_lossy().to_string();
    let gateway =
        McpPaymentGateway::new(pool.clone(), mcp_server_bin(), db_url, CHECKOUT_ORIGIN).unwrap();
    let outcome = process_next_create_payment_job(
        &pool,
        &gateway,
        &CreatePaymentConfig::new(CHECKOUT_ORIGIN),
    )
    .await
    .unwrap();
    assert!(matches!(outcome, CreatePaymentOutcome::Recorded { .. }));
}
