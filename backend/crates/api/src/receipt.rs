//! Receipt PDF download and optional one-shot email delivery routes (T057–T058, E23–E26).
//!
//! Security & privacy guarantees:
//! - Strictly requires an authenticated owner session and a `PAID` order with a committed settlement.
//! - PDF is generated server-side from verified DB snapshots only (no client-supplied totals/items).
//! - Email address is validated, used once in-flight, and NEVER persisted to PostgreSQL.

use application::receipt::{
    ReceiptError, build_receipt_for_owner, render_receipt_pdf, validate_email,
};
use axum::{
    Router,
    extract::{Path, State},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use bytes::Bytes;
use http::{HeaderMap, HeaderValue, StatusCode, header};
use infrastructure::mailer::ReceiptMailer;
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::session::{
    ApiError, AppState, authenticate_web_mutation, authenticate_web_session, json_response,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SendReceiptEmailBody {
    email: String,
    #[serde(default)]
    request_id: Option<String>,
}

pub fn routes(state: AppState) -> Router {
    Router::new()
        .route("/api/v1/orders/{order_id}/receipt", get(get_receipt_pdf))
        .route(
            "/api/v1/orders/{order_id}/receipt/email",
            post(send_receipt_email),
        )
        .with_state(state)
}

async fn get_receipt_pdf(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(order_id): Path<Uuid>,
) -> Result<Response, ApiError> {
    let session = authenticate_web_session(&state, &headers).await?;
    let principal = session.principal()?;

    let receipt = build_receipt_for_owner(&state.pool, &principal, order_id)
        .await
        .map_err(map_receipt_error)?;

    let pdf_bytes = render_receipt_pdf(&receipt);
    let mut response = (StatusCode::OK, pdf_bytes).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/pdf"),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response.headers_mut().insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("strict-origin-when-cross-origin"),
    );
    if let Ok(disposition) =
        HeaderValue::from_str(&format!("inline; filename=\"receipt-{order_id}.pdf\""))
    {
        response
            .headers_mut()
            .insert(header::CONTENT_DISPOSITION, disposition);
    }
    Ok(response)
}

async fn send_receipt_email(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(order_id): Path<Uuid>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let session = authenticate_web_mutation(&state, &headers).await?;
    let principal = session.principal()?;

    let payload: SendReceiptEmailBody = serde_json::from_slice(&body)
        .map_err(|_| ApiError::bad_request("Invalid JSON request body"))?;

    if !validate_email(&payload.email) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "INVALID_EMAIL",
            "Invalid recipient email address",
            false,
        ));
    }

    let request_id = match payload.request_id {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed.len() > 128 {
                return Err(ApiError::bad_request(
                    "request_id must be between 1 and 128 characters",
                ));
            }
            Some(trimmed.to_owned())
        }
        None => None,
    };

    // Always verify ownership and PAID status before sending or deduplicating.
    let receipt = build_receipt_for_owner(&state.pool, &principal, order_id)
        .await
        .map_err(map_receipt_error)?;

    if let Some(ref req_id) = request_id
        && !state.claim_receipt_email_request(session.session_id, order_id, req_id)
    {
        return Ok(json_response(
            StatusCode::OK,
            &json!({ "sent": true, "deduplicated": true }),
            None,
        ));
    }

    let pdf_bytes = render_receipt_pdf(&receipt);
    let subject = format!("Saidee Store Receipt - Order {}", receipt.order_id);
    let body_text = format!(
        "Thank you for your payment. Attached is your receipt for order {}.",
        receipt.order_id
    );
    let pdf_filename = format!("receipt-{}.pdf", receipt.order_id);

    // Single delivery attempt with NO automatic retry (E25).
    if state
        .mailer
        .send_receipt_email(
            &payload.email,
            &subject,
            &body_text,
            &pdf_filename,
            &pdf_bytes,
        )
        .await
        .is_err()
    {
        if let Some(ref req_id) = request_id {
            state.release_receipt_email_request(session.session_id, order_id, req_id);
        }
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "EMAIL_SEND_FAILED",
            "Unable to send receipt email; please download the PDF receipt instead",
            true,
        ));
    }

    Ok(json_response(
        StatusCode::OK,
        &json!({ "sent": true, "deduplicated": false }),
        None,
    ))
}

fn map_receipt_error(err: ReceiptError) -> ApiError {
    match err {
        ReceiptError::NotFound => ApiError::not_found("Order not found"),
        ReceiptError::NotPaid => ApiError::new(
            StatusCode::CONFLICT,
            "ORDER_NOT_PAID",
            "Receipt is only available for PAID orders",
            false,
        ),
        ReceiptError::Database(_) => ApiError::internal(),
    }
}
