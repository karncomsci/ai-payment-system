//! T060 — Contract tests for Stripe test Checkout Sessions (FR-011, E08).

use api::{ApiConfig, app};
use axum::body::Body;
use http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::Value;
use sqlx::PgPool;
use tower::ServiceExt;

#[path = "support/stripe.rs"]
mod support;
use support::{WEB_ORIGIN, create_web_session};

const PATH: &str = "/api/v1/stripe/checkout-sessions";

async fn call(
    app: &axum::Router,
    origin: &str,
    path: &str,
    cookie: &str,
    csrf: &str,
) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(if path == PATH {
            Method::POST
        } else {
            Method::GET
        })
        .uri(path)
        .header(header::ORIGIN, origin)
        .header(header::COOKIE, cookie)
        .header("X-CSRF-Token", csrf)
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}

#[sqlx::test(migrations = "../../migrations")]
async fn checkout_checks_auth_and_csrf_before_provider_config(pool: PgPool) {
    let app = app(pool, ApiConfig::mock_default());
    let (cookie, csrf) = create_web_session(&app, WEB_ORIGIN).await;
    let preview = std::env::var("STRIPE_CHECKOUT_TEST_ENABLED").as_deref() == Ok("true");
    let bad_status_path = "/api/v1/stripe/checkout-sessions/cs_test_bad!";
    for path in [PATH, bad_status_path] {
        assert_eq!(
            call(&app, WEB_ORIGIN, path, "", "").await.0,
            StatusCode::UNAUTHORIZED
        );
        // SQLx may load a test-mode flag from .env. HTTP origins can never call Stripe.
        let expected = if path == PATH && preview {
            StatusCode::SERVICE_UNAVAILABLE
        } else {
            StatusCode::NOT_FOUND
        };
        let (status, body) = call(&app, WEB_ORIGIN, path, &cookie, &csrf).await;
        assert_eq!(status, expected);
        assert!(body.get("client_secret").is_none());
    }
    assert_eq!(
        call(&app, WEB_ORIGIN, PATH, &cookie, "wrong").await.0,
        StatusCode::FORBIDDEN
    );
    // A read requires an authenticated session before any Stripe session lookup.
    let (status, body) = call(
        &app,
        WEB_ORIGIN,
        "/api/v1/stripe/checkout-sessions/cs_test_invalid",
        &cookie,
        "",
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(body.get("client_secret").is_none());
}

#[sqlx::test(migrations = "../../migrations")]
#[ignore = "requires Stripe test credentials, preview enabled and a demo Price"]
async fn preview_secret_and_status_belong_only_to_the_creating_session(pool: PgPool) {
    let origin = "https://localhost:3443";
    let app = app(
        pool.clone(),
        ApiConfig {
            allowed_origin: origin.into(),
            ..ApiConfig::mock_default()
        },
    );
    let (cookie, csrf) = create_web_session(&app, origin).await;
    let (other, _) = create_web_session(&app, origin).await;
    let (created, body) = call(&app, origin, PATH, &cookie, &csrf).await;
    assert_eq!(created, StatusCode::OK);
    let (id, secret) = body["client_secret"]
        .as_str()
        .unwrap()
        .split_once("_secret_")
        .unwrap();
    assert!(id.starts_with("cs_test_") && !secret.is_empty());
    assert!(
        body["publishable_key"]
            .as_str()
            .unwrap()
            .starts_with("pk_test_")
    );
    let path = format!("{PATH}/{id}");
    let (status, body) = call(&app, origin, &path, &cookie, "").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "open");
    assert_eq!(body["payment_status"], "unpaid");
    assert!(body.get("client_secret").is_none());
    let (status, body) = call(&app, origin, &path, &other, "").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(body.get("client_secret").is_none());
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM orders")
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
}
