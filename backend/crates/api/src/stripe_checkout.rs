//! Stripe Checkout Studio preview and the website's read-only Stripe return status.

use std::env;

use axum::{
    Router,
    extract::{Path, State},
    response::Response,
    routing::{get, post},
};
use http::{HeaderMap, StatusCode};
use infrastructure::stripe::{Stripe, identifier};
use serde_json::json;

use crate::session::{
    ApiError, AppState, authenticate_web_mutation, authenticate_web_session, json_response,
};

pub fn routes(state: AppState) -> Router {
    Router::new()
        .route("/api/v1/stripe/checkout-sessions", post(create))
        .route("/api/v1/stripe/checkout-sessions/{id}", get(status))
        .with_state(state)
}

fn preview_enabled() -> bool {
    env::var("STRIPE_CHECKOUT_TEST_ENABLED").as_deref() == Ok("true")
}

async fn create(State(state): State<AppState>, headers: HeaderMap) -> Result<Response, ApiError> {
    let session = authenticate_web_mutation(&state, &headers).await?;
    if !preview_enabled() {
        return Err(ApiError::not_found("Stripe test checkout is disabled"));
    }
    let stripe = Stripe::test(&state.config.allowed_origin).ok_or_else(unavailable)?;
    let price = env::var("STRIPE_TEST_PRICE_ID")
        .ok()
        .filter(|price| identifier(price, "price_") && price != "price_replace_me")
        .ok_or_else(unavailable)?;
    let reference = session.session_id_str;
    let form = stripe
        .form(&reference)
        .extend_pairs([
            ("line_items[0][price]", price.as_str()),
            ("line_items[0][quantity]", "1"),
        ])
        .finish();
    let result = stripe
        .create(form, format!("studio-test-{reference}"))
        .await
        .map_err(|_| unavailable())?;
    if !result.owned_by(&reference)
        || result.status != "open"
        || result.payment_status != "unpaid"
        || result.expires_at <= chrono::Utc::now().timestamp()
    {
        return Err(unavailable());
    }
    let client_secret = result
        .client_secret
        .filter(|token| !token.is_empty())
        .ok_or_else(unavailable)?;
    Ok(json_response(
        StatusCode::OK,
        &json!({"client_secret": client_secret, "publishable_key": stripe.publishable_key}),
        None,
    ))
}

async fn status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let session = authenticate_web_session(&state, &headers).await?;
    let stripe = Stripe::test(&state.config.allowed_origin)
        .ok_or_else(|| ApiError::not_found("Stripe checkout is disabled"))?;
    if !identifier(&id, "cs_test_") {
        return Err(ApiError::not_found("Stripe test session not found"));
    }
    let order = crate::stripe_order::owned_order(&state, &session, &id).await?;
    if order.is_none() && !preview_enabled() {
        return Err(ApiError::not_found("Stripe test session not found"));
    }
    let result = stripe.get(&id).await.map_err(|_| unavailable())?;
    let reference = order
        .as_ref()
        .map_or(session.session_id_str.as_str(), |(_, reference, _)| {
            reference
        });
    if result.id != id || !result.owned_by(reference) {
        return Err(ApiError::not_found("Stripe test session not found"));
    }
    Ok(json_response(
        StatusCode::OK,
        &json!({"status": result.status, "payment_status": result.payment_status,
        "order_id": order.as_ref().map(|(id, _, _)| id),
        "order_status": order.as_ref().map(|(_, _, status)| status)}),
        None,
    ))
}

pub(crate) fn unavailable() -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "STRIPE_TEST_UNAVAILABLE",
        "Stripe test checkout is unavailable",
        true,
    )
}
