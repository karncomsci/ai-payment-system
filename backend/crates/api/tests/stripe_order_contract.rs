//! T064 — Contract tests for Stripe order checkout (FR-011, FR-009, E08).

use api::{ApiConfig, app};
use axum::body::Body;
use http::{Method, Request, StatusCode, header};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

#[path = "support/stripe.rs"]
mod support;
use api::session::{AppState, authenticate_web_session};
use application::{
    cart::update_cart_item,
    checkout::{ConfirmCheckout, PaymentMethod, confirm_checkout, issue_checkout_action},
    quote::{QuoteRequest, create_checkout_quote},
};
use support::{WEB_ORIGIN, create_web_session};

async fn pending_stripe_order(pool: &PgPool, cookie: &str, variant_id: Uuid) -> Uuid {
    let state = AppState::new(pool.clone(), ApiConfig::mock_default());
    let mut headers = http::HeaderMap::new();
    headers.insert(header::COOKIE, cookie.parse().unwrap());
    let session = authenticate_web_session(&state, &headers).await.unwrap();
    let principal = session.principal().unwrap();
    let owner_id = session.owner_id;
    let cart_id: Uuid = sqlx::query_scalar("SELECT id FROM carts WHERE session_id=$1")
        .bind(session.session_id)
        .fetch_one(pool)
        .await
        .unwrap();
    let address_id: Uuid = sqlx::query_scalar(
        "INSERT INTO addresses (cart_id, owner_id, recipient, phone, address_line, postal_code, service_area)
         VALUES ($1, $2, 'Test Buyer', '0800000000', '1 Test Rd', '10110', 'bangkok') RETURNING id",
    )
    .bind(cart_id)
    .bind(owner_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let cart_version = update_cart_item(pool, &principal, cart_id, variant_id, 1, 1)
        .await
        .unwrap();
    let quote = create_checkout_quote(
        pool,
        &principal,
        QuoteRequest {
            cart_id,
            cart_version,
            address_id,
            shipping_option: "STANDARD",
            coupon: None,
        },
        10,
        true,
    )
    .await
    .unwrap();
    let method = PaymentMethod::Stripe;
    let action_ref = issue_checkout_action(pool, &principal, quote.quote_id, quote.version, method)
        .await
        .unwrap();
    let confirmed = confirm_checkout(
        pool,
        &principal,
        ConfirmCheckout {
            quote_id: quote.quote_id,
            quote_version: quote.version,
            action_ref,
            method,
        },
        35,
    )
    .await
    .unwrap();
    let provider_ref = format!("cs_test_{}", confirmed.order_id.simple());
    sqlx::query(
        "UPDATE payment_attempts SET status='PENDING', provider_ref=$3,
             expiry=(SELECT date_trunc('second', min(original_deadline))
                     FROM inventory_reservations WHERE order_id=$2)
         WHERE intent_id=$1",
    )
    .bind(confirmed.payment_intent_id)
    .bind(confirmed.order_id)
    .bind(provider_ref)
    .execute(pool)
    .await
    .unwrap();
    confirmed.order_id
}

#[sqlx::test(migrations = "../../migrations")]
async fn only_owner_can_open_current_pending_stripe_order(pool: PgPool) {
    let config = ApiConfig::mock_default();
    let app = app(pool.clone(), config);
    let (cookie, csrf) = create_web_session(&app, WEB_ORIGIN).await;
    let (other, other_csrf) = create_web_session(&app, WEB_ORIGIN).await;
    sqlx::raw_sql(include_str!("../../../seeds/mock.sql"))
        .execute(&pool)
        .await
        .unwrap();
    let variant_id: Uuid = sqlx::query_scalar("SELECT id FROM variants WHERE sku = 'tee-black-m'")
        .fetch_one(&pool)
        .await
        .unwrap();

    let order_id = pending_stripe_order(&pool, &cookie, variant_id).await;
    let other_order_id = pending_stripe_order(&pool, &other, variant_id).await;

    let open = |cookie: &str, csrf: &str, order_id: Uuid| {
        let request = Request::builder()
            .method(Method::POST)
            .uri(format!("/api/v1/orders/{order_id}/stripe-checkout"))
            .header(header::ORIGIN, WEB_ORIGIN)
            .header(header::COOKIE, cookie)
            .header("X-CSRF-Token", csrf)
            .body(Body::empty())
            .unwrap();
        app.clone().oneshot(request)
    };
    assert_eq!(
        open("", "", order_id).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        open(&cookie, "wrong", order_id).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    // Another session cannot open this order, even though it has its own eligible order.
    assert_eq!(
        open(&other, &other_csrf, order_id).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        open(&cookie, &csrf, other_order_id).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
    // Both owners get as far as the disabled provider on their own orders.
    assert_eq!(
        open(&cookie, &csrf, order_id).await.unwrap().status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        open(&other, &other_csrf, other_order_id)
            .await
            .unwrap()
            .status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    // Only PENDING_PAYMENT orders are eligible, and rejected calls do not change state.
    sqlx::query("UPDATE orders SET status='REVIEW_REQUIRED' WHERE id=$1")
        .bind(order_id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        open(&cookie, &csrf, order_id).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        open(&other, &other_csrf, other_order_id)
            .await
            .unwrap()
            .status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    let statuses: Vec<(Uuid, String)> = sqlx::query_as("SELECT id, status FROM orders ORDER BY id")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(
        statuses.iter().find(|(id, _)| *id == order_id).unwrap().1,
        "REVIEW_REQUIRED"
    );
    assert_eq!(
        statuses
            .iter()
            .find(|(id, _)| *id == other_order_id)
            .unwrap()
            .1,
        "PENDING_PAYMENT"
    );
}
