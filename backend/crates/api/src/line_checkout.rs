//! `POST /api/v1/line/mock-checkout` (`resolveLineMockCheckout`, T042, E08).
//!
//! Verifies `Origin`, `Authorization: Bearer <LINE ID token>` (issuer, audience, expiry, sub),
//! and matches `sub` against the LINE order owner from the configured OA destination.
//! Independent of `form_grants.used_at`. Read-only: never creates or settles a payment.

use axum::{Router, extract::State, response::Response, routing::post};
use bytes::Bytes;
use chrono::{DateTime, Utc};
use http::{HeaderMap, StatusCode, header};
use infrastructure::mock_payment::MockPaymentProvider;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::FromRow;
use uuid::Uuid;

use crate::{
    line_form::verify_line_id_token,
    session::{ApiError, AppState, json_response, verify_origin},
};

pub fn routes(state: AppState) -> Router {
    Router::new()
        .route(
            "/api/v1/line/mock-checkout",
            post(resolve_line_mock_checkout),
        )
        .with_state(state)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResolveRequest {
    checkout_ref: String,
}

#[derive(FromRow)]
struct LinePaymentRow {
    order_id: Uuid,
    payment_attempt_id: Uuid,
    method: String,
    mode: String,
    status: String,
    amount_minor: i64,
    currency: String,
    artifact: Option<Value>,
    expiry: Option<DateTime<Utc>>,
    verified_at: Option<DateTime<Utc>>,
}

async fn resolve_line_mock_checkout(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    verify_origin(&headers, &state.config.allowed_origin)?;

    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::unauthorized("Missing Authorization Bearer LINE ID token"))?;

    let verified = verify_line_id_token(bearer, &state.config.line, Utc::now().timestamp()).await?;

    let req: ResolveRequest = serde_json::from_slice(&body)
        .map_err(|_| ApiError::bad_request("Invalid mock checkout request"))?;
    let checkout_ref = req.checkout_ref.trim();
    if checkout_ref.is_empty() {
        return Err(ApiError::bad_request("checkout_ref is required"));
    }
    let pref_uuid =
        Uuid::parse_str(checkout_ref).map_err(|_| ApiError::not_found("Payment link not found"))?;

    let row: Option<LinePaymentRow> = sqlx::query_as(
        "SELECT o.id AS order_id,
                p.id AS payment_attempt_id,
                i.method,
                p.mode,
                p.status,
                o.amount_minor,
                o.currency,
                p.artifact,
                p.expiry,
                p.verified_at
         FROM orders o
         JOIN carts c ON c.id = o.cart_id
         JOIN sessions s ON s.id = c.session_id
         JOIN payment_intents i
           ON i.order_id = o.id
          AND i.generation = o.generation
          AND i.method = 'LINK'
          AND i.mode = 'mock'
         JOIN payment_attempts p
           ON p.intent_id = i.id
          AND p.order_id = o.id
          AND p.provider_ref = $1
          AND p.mode = 'mock'
          AND p.status = 'PENDING'
         WHERE o.channel = 'LINE'
           AND o.status = 'PENDING_PAYMENT'
           AND s.channel = 'LINE'
           AND s.line_destination = $2
           AND s.line_user_id = $3
           AND p.expiry IS NOT NULL
           AND p.expiry > statement_timestamp()
         LIMIT 1",
    )
    .bind(checkout_ref)
    .bind(&state.config.line.destination)
    .bind(&verified.sub)
    .fetch_optional(&state.pool)
    .await
    .map_err(|_| ApiError::internal())?;

    let Some(row) = row else {
        return Err(ApiError::not_found(
            "Payment link is unavailable for this LINE account",
        ));
    };

    let url_str = row
        .artifact
        .as_ref()
        .and_then(|a| a.get("checkout_url"))
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::not_found("Payment link unavailable"))?;

    let checker = MockPaymentProvider::new(state.pool.clone(), &state.config.checkout_origin)
        .map_err(|_| ApiError::internal())?;
    if !checker.owns_checkout_url(url_str, row.order_id, pref_uuid) {
        return Err(ApiError::not_found("Payment link origin mismatch"));
    }

    let mut payload = json!({
        "order_id": row.order_id.to_string(),
        "payment_attempt_id": row.payment_attempt_id.to_string(),
        "method": row.method,
        "mode": row.mode,
        "status": row.status,
        "amount_minor": row.amount_minor,
        "currency": row.currency,
        "checkout_url": url_str,
    });
    let obj = payload.as_object_mut().expect("object");
    if let Some(exp) = row.expiry {
        obj.insert("expires_at".into(), json!(exp.to_rfc3339()));
    }
    if let Some(ver) = row.verified_at {
        obj.insert("verified_at".into(), json!(ver.to_rfc3339()));
    }

    Ok(json_response(StatusCode::OK, &payload, None))
}
