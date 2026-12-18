use std::{env, fmt::Write};

use axum::{
    Router,
    extract::{DefaultBodyLimit, Path, State},
    response::Response,
    routing::post,
};
use bytes::Bytes;
use chrono::Utc;
use hmac::{Hmac, Mac};
use http::{HeaderMap, StatusCode};
use infrastructure::stripe::{Stripe, identifier};
use serde::Deserialize;
use serde_json::json;
use sha2::Sha256;
use uuid::Uuid;

use crate::session::{
    ApiError, AppState, AuthenticatedWebSession, authenticate_web_mutation, constant_time_eq,
    json_response,
};

pub fn routes(state: AppState) -> Router {
    Router::new()
        .route(
            "/api/v1/orders/{id}/stripe-checkout",
            post(open_order_checkout),
        )
        .route(
            "/api/v1/stripe/webhook",
            post(webhook).layer(DefaultBodyLimit::max(256 * 1024)),
        )
        .with_state(state)
}

pub(crate) fn enabled(state: &AppState) -> bool {
    Stripe::for_orders(&state.config.allowed_origin).is_some()
}

async fn open_order_checkout(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Response, ApiError> {
    let session = authenticate_web_mutation(&state, &headers).await?;
    let (provider_ref, merchant_ref, amount_minor): (String, String, i64) = sqlx::query_as(
        "SELECT p.provider_ref, i.merchant_ref, o.amount_minor FROM orders o
         JOIN carts c ON c.id=o.cart_id JOIN payment_intents i ON i.order_id=o.id AND i.generation=o.generation
         JOIN payment_attempts p ON p.intent_id=i.id AND p.order_id=o.id
         WHERE o.id=$1 AND o.channel='WEB' AND o.owner_id=$2 AND c.session_id=$3
           AND o.status='PENDING_PAYMENT' AND p.status='PENDING' AND p.mode='stripe_test'
           AND p.provider='stripe' AND p.expiry>statement_timestamp() AND p.provider_ref IS NOT NULL
           AND NOT EXISTS (SELECT 1 FROM method_change_requests m WHERE m.order_id=o.id
                           AND m.generation=o.generation AND m.state='CANCELLING')")
        .bind(id).bind(session.owner_id).bind(session.session_id).fetch_optional(&state.pool).await
        .map_err(|_| ApiError::internal())?.ok_or_else(|| ApiError::not_found("Stripe order checkout is not available"))?;

    let stripe = Stripe::for_orders(&state.config.allowed_origin)
        .ok_or_else(crate::stripe_checkout::unavailable)?;
    let result = stripe
        .get(&provider_ref)
        .await
        .map_err(|_| crate::stripe_checkout::unavailable())?;
    if result.id != provider_ref
        || !result.owned_by(&merchant_ref)
        || result.status != "open"
        || result.payment_status != "unpaid"
        || result.amount_total != Some(amount_minor)
        || result.currency.as_deref() != Some("thb")
        || result.expires_at <= Utc::now().timestamp()
    {
        return Err(ApiError::not_found(
            "Stripe order checkout is not available",
        ));
    }
    let token = result
        .client_secret
        .filter(|secret| !secret.is_empty())
        .ok_or_else(crate::stripe_checkout::unavailable)?;
    Ok(json_response(
        StatusCode::OK,
        &json!({"client_secret": token, "publishable_key": stripe.publishable_key}),
        None,
    ))
}

pub(crate) async fn owned_order(
    state: &AppState,
    session: &AuthenticatedWebSession,
    provider_ref: &str,
) -> Result<Option<(Uuid, String, String)>, ApiError> {
    sqlx::query_as("SELECT o.id, i.merchant_ref, o.status FROM orders o JOIN carts c ON c.id=o.cart_id
        JOIN payment_intents i ON i.order_id=o.id JOIN payment_attempts p ON p.order_id=o.id AND p.intent_id=i.id
        WHERE o.channel='WEB' AND o.owner_id=$1 AND c.session_id=$2 AND p.provider='stripe'
          AND p.mode='stripe_test' AND p.provider_ref=$3")
        .bind(session.owner_id).bind(session.session_id).bind(provider_ref)
        .fetch_optional(&state.pool).await.map_err(|_| ApiError::internal())
}

#[derive(Deserialize)]
struct Event {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    livemode: bool,
    data: EventData,
}

#[derive(Deserialize)]
struct EventData {
    object: EventSession,
}
#[derive(Deserialize)]
struct EventSession {
    id: String,
}

async fn webhook(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    let secret = env::var("STRIPE_WEBHOOK_SECRET")
        .ok()
        .filter(|key| identifier(key, "whsec_"))
        .filter(|_| Stripe::for_orders(&state.config.allowed_origin).is_some())
        .ok_or_else(|| ApiError::not_found("Stripe webhook is disabled"))?;
    let signature = headers
        .get("Stripe-Signature")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    if !valid_signature(&secret, signature, &body, Utc::now().timestamp()) {
        return Err(ApiError::bad_request("Invalid Stripe signature"));
    }
    let event: Event =
        serde_json::from_slice(&body).map_err(|_| ApiError::bad_request("Invalid Stripe event"))?;
    if event.livemode
        || !matches!(
            event.kind.as_str(),
            "checkout.session.completed"
                | "checkout.session.expired"
                | "checkout.session.async_payment_succeeded"
        )
    {
        return Ok(StatusCode::NO_CONTENT);
    }
    if !identifier(&event.id, "evt_") || !identifier(&event.data.object.id, "cs_test_") {
        return Err(ApiError::bad_request("Invalid Stripe event reference"));
    }
    sqlx::query("INSERT INTO outbox_jobs (kind,business_key,payload)
        SELECT 'reconcile_stripe_checkout',$1,jsonb_build_object('event_id',$1::text,'session_id',$2::text)
        WHERE EXISTS (SELECT 1 FROM payment_attempts WHERE provider='stripe' AND mode='stripe_test' AND provider_ref=$2)
        ON CONFLICT (kind,business_key) DO NOTHING")
        .bind(event.id).bind(event.data.object.id).execute(&state.pool).await.map_err(|_| ApiError::internal())?;
    Ok(StatusCode::NO_CONTENT)
}

fn valid_signature(secret: &str, header: &str, body: &[u8], now: i64) -> bool {
    let Some(timestamp) = header
        .split(',')
        .find_map(|part| part.trim().strip_prefix("t="))
    else {
        return false;
    };
    let Ok(time) = timestamp.parse::<i64>() else {
        return false;
    };
    if now.abs_diff(time) > 300 {
        return false;
    }
    let mut mac =
        Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key length");
    mac.update(timestamp.as_bytes());
    mac.update(b".");
    mac.update(body);
    let mut expected = String::with_capacity(64);
    for byte in mac.finalize().into_bytes() {
        write!(expected, "{byte:02x}").expect("string write");
    }
    header
        .split(',')
        .filter_map(|part| part.trim().strip_prefix("v1="))
        .any(|candidate| constant_time_eq(expected.as_bytes(), candidate.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_a_fresh_signature_over_the_unmodified_body() {
        let body = br#"{"id":"evt_test"}"#;
        let mut mac = Hmac::<Sha256>::new_from_slice(b"whsec_test").unwrap();
        mac.update(b"1000.");
        mac.update(body);
        let signature = format!("t=1000,v1={:x}", mac.finalize().into_bytes());
        assert!(valid_signature("whsec_test", &signature, body, 1300));
        assert!(!valid_signature("whsec_test", &signature, body, 1301));
        assert!(!valid_signature("whsec_test", &signature, br#"{}"#, 1000));
        assert!(!valid_signature(
            "whsec_test",
            &signature,
            br#"{ "id":"evt_test"}"#,
            1000
        ));
        assert!(!valid_signature("whsec_wrong", &signature, body, 1000));
    }
}
