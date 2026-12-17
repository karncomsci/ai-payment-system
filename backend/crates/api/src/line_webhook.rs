//! LINE Messaging API webhook ingress (T041, FR-003, FR-008, E03, E09).
//!
//! Security & durability invariants (`contracts/channels.md`):
//! - Reads raw unmodified bytes (bounded by `MAX_WEBHOOK_BYTES`) BEFORE JSON parsing.
//! - Requires a single `X-Line-Signature` header, strictly Base64-decodes it, and verifies
//!   `HMAC-SHA256(channel_secret, raw_body)` in constant time BEFORE parsing JSON.
//! - Rejects wrong `destination` before writing any inbox row.
//! - Accepts only 1:1 user events (`source.type == "user"` with non-empty `source.userId`);
//!   ignores group/room events.
//! - Atomically inserts `(destination, webhook_event_id)` into `line_inbox` with
//!   `ON CONFLICT DO NOTHING` (ignoring `isRedelivery`) and commits BEFORE returning `200 OK`.
//! - Returns `500` (`retryable: true`) if durable persistence fails so LINE can redeliver.

use axum::{
    Router,
    extract::{DefaultBodyLimit, State},
    response::Response,
    routing::post,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use bytes::Bytes;
use hmac::{Hmac, Mac};
use http::{HeaderMap, StatusCode};
use serde::Deserialize;
use serde_json::json;
use sha2::Sha256;

use crate::session::{ApiError, AppState, constant_time_eq, json_response};

type HmacSha256 = Hmac<Sha256>;

const MAX_WEBHOOK_BYTES: usize = 256 * 1024;

pub fn routes(state: AppState) -> Router {
    Router::new()
        .route(
            "/api/v1/line/webhook",
            post(line_webhook).layer(DefaultBodyLimit::max(MAX_WEBHOOK_BYTES)),
        )
        .with_state(state)
}

/// Compute Base64-encoded `HMAC-SHA256(secret, raw_body)`.
pub fn sign_line_body(secret: &str, raw_body: &[u8]) -> String {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key size");
    mac.update(raw_body);
    STANDARD.encode(mac.finalize().into_bytes())
}

fn verify_line_signature(
    headers: &HeaderMap,
    secret: &str,
    raw_body: &[u8],
) -> Result<(), ApiError> {
    let mut sig_headers = headers.get_all("X-Line-Signature").iter();
    let Some(first) = sig_headers.next() else {
        return Err(ApiError::unauthorized("Missing X-Line-Signature header"));
    };
    if sig_headers.next().is_some() {
        return Err(ApiError::unauthorized("Multiple X-Line-Signature headers"));
    }
    let sig_str = first
        .to_str()
        .map_err(|_| ApiError::unauthorized("Invalid X-Line-Signature encoding"))?;
    if sig_str.is_empty() || sig_str.trim() != sig_str {
        return Err(ApiError::unauthorized("Malformed X-Line-Signature header"));
    }

    let provided_mac = STANDARD
        .decode(sig_str.as_bytes())
        .map_err(|_| ApiError::unauthorized("Invalid Base64 in X-Line-Signature"))?;

    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key size");
    mac.update(raw_body);
    let expected_mac = mac.finalize().into_bytes();

    if !constant_time_eq(&provided_mac, expected_mac.as_slice()) {
        return Err(ApiError::unauthorized("Invalid X-Line-Signature"));
    }
    Ok(())
}

#[derive(Deserialize)]
struct WebhookPayload {
    destination: String,
    events: Vec<WebhookEvent>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WebhookEvent {
    #[serde(rename = "type")]
    event_type: String,
    webhook_event_id: Option<String>,
    timestamp: Option<i64>,
    reply_token: Option<String>,
    source: Option<EventSource>,
    message: Option<EventMessage>,
    postback: Option<EventPostback>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EventSource {
    #[serde(rename = "type")]
    source_type: String,
    user_id: Option<String>,
}

#[derive(Deserialize)]
struct EventMessage {
    #[serde(rename = "type")]
    message_type: String,
    text: Option<String>,
}

#[derive(Deserialize)]
struct EventPostback {
    data: String,
}

async fn line_webhook(
    State(state): State<AppState>,
    headers: HeaderMap,
    raw_body: Bytes,
) -> Result<Response, ApiError> {
    if raw_body.len() > MAX_WEBHOOK_BYTES {
        return Err(ApiError::bad_request("Webhook payload exceeds size limit"));
    }

    // 1. Verify HMAC-SHA256 over unmodified raw bytes BEFORE parsing JSON.
    verify_line_signature(&headers, &state.config.line.channel_secret, &raw_body)?;

    // 2. Parse JSON only after signature verification succeeds.
    let payload: WebhookPayload = serde_json::from_slice(&raw_body)
        .map_err(|_| ApiError::bad_request("Invalid LINE webhook JSON"))?;

    let destination = payload.destination.trim();
    if destination.is_empty() || destination != state.config.line.destination {
        return Err(ApiError::forbidden(
            "Webhook destination does not match configured OA",
        ));
    }

    // Empty events batch is valid after signature & destination verification.
    if payload.events.is_empty() {
        return Ok(json_response(
            StatusCode::OK,
            &json!({ "accepted": 0 }),
            None,
        ));
    }

    // 3. Persist all valid 1:1 user events atomically before replying 2xx.
    let mut tx = state.pool.begin().await.map_err(|_| ApiError::internal())?;
    let mut accepted = 0usize;

    for event in payload.events {
        // Ignore group/room events or events without a verified 1:1 userId.
        let Some(source) = event.source else {
            continue;
        };
        if source.source_type != "user" {
            continue;
        }
        let Some(user_id) = source
            .user_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(event_id) = event
            .webhook_event_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };

        let message_text = event
            .message
            .filter(|m| m.message_type == "text")
            .and_then(|m| m.text);
        let postback_data = event.postback.map(|p| p.data);

        // Store minimal event metadata required for idempotent worker processing.
        let minimal_payload = json!({
            "event_type": event.event_type,
            "user_id": user_id,
            "timestamp": event.timestamp,
            "reply_token": event.reply_token,
            "message_text": message_text,
            "postback_data": postback_data,
        });

        let inserted: Option<uuid::Uuid> = sqlx::query_scalar(
            "INSERT INTO line_inbox (destination, webhook_event_id, payload)
             VALUES ($1, $2, $3)
             ON CONFLICT (destination, webhook_event_id) DO NOTHING
             RETURNING id",
        )
        .bind(destination)
        .bind(event_id)
        .bind(minimal_payload)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| ApiError::internal())?;

        if inserted.is_some() {
            accepted += 1;
        }
    }

    tx.commit().await.map_err(|_| ApiError::internal())?;
    Ok(json_response(
        StatusCode::OK,
        &json!({ "accepted": accepted }),
        None,
    ))
}
