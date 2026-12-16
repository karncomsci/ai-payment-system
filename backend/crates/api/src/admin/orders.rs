use axum::{
    Router,
    extract::{Path, State},
    response::Response,
    routing::{get, post},
};
use http::{HeaderMap, StatusCode};
use infrastructure::jobs::JobKind;
use serde::Serialize;
use serde_json::json;
use sqlx::FromRow;
use uuid::Uuid;

use super::{authenticate, authenticate_mutation, record_audit};
use crate::{
    session::{ApiError, AppState, json_response},
    web::parse_uuid,
};

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/admin/orders", get(orders))
        .route("/api/v1/admin/operations", get(metrics))
        .route(
            "/api/v1/admin/orders/{id}/reconcile",
            post(request_reconciliation),
        )
}

async fn metrics(State(state): State<AppState>, headers: HeaderMap) -> Result<Response, ApiError> {
    let mut tx = state.pool.begin().await.map_err(|_| ApiError::internal())?;
    authenticate(&state, &headers, &mut tx)
        .await?
        .require_role("OPERATIONS")?;
    let metrics = application::operations::snapshot(&mut tx)
        .await
        .map_err(|_| ApiError::internal())?;
    tx.commit().await.map_err(|_| ApiError::internal())?;
    Ok(json_response(
        StatusCode::OK,
        &json!({ "attention": metrics.needs_attention(), "metrics": metrics }),
        None,
    ))
}

#[derive(FromRow, Serialize)]
struct OrderSummary {
    id: Uuid,
    status: String,
    channel: String,
    amount_minor: i64,
    mode: String,
    payment_status: Option<String>,
    reconciliation: Option<String>,
    updated_at: chrono::DateTime<chrono::Utc>,
}

async fn orders(State(state): State<AppState>, headers: HeaderMap) -> Result<Response, ApiError> {
    let mut tx = state.pool.begin().await.map_err(|_| ApiError::internal())?;
    authenticate(&state, &headers, &mut tx)
        .await?
        .require_role("OPERATIONS")?;
    let orders: Vec<OrderSummary> = sqlx::query_as(
        "SELECT o.id, o.status, o.channel, o.amount_minor, i.mode, p.status AS payment_status,
                j.state AS reconciliation, o.updated_at
         FROM orders o JOIN payment_intents i ON i.order_id = o.id AND i.generation = o.generation
         LEFT JOIN LATERAL (
             SELECT status FROM payment_attempts WHERE intent_id = i.id
             ORDER BY created_at DESC, id DESC LIMIT 1
         ) p ON true
         LEFT JOIN outbox_jobs j ON j.kind = $1 AND j.business_key = o.id::text
         ORDER BY (o.status = 'REVIEW_REQUIRED' OR p.status = 'UNKNOWN') DESC NULLS LAST,
                  o.updated_at DESC, o.id DESC LIMIT 100",
    )
    .bind(JobKind::AdminReconcilePayment)
    .fetch_all(&mut *tx)
    .await
    .map_err(|_| ApiError::internal())?;
    tx.commit().await.map_err(|_| ApiError::internal())?;
    Ok(json_response(
        StatusCode::OK,
        &json!({ "orders": orders }),
        None,
    ))
}

async fn request_reconciliation(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let mut tx = state.pool.begin().await.map_err(|_| ApiError::internal())?;
    let admin = authenticate_mutation(&state, &headers, &mut tx).await?;
    admin.require_role("OPERATIONS")?;
    let order_id = parse_uuid(&id, "id")?;
    let eligible = sqlx::query_scalar::<_, bool>(
        "SELECT o.status IN ('PENDING_PAYMENT', 'REVIEW_REQUIRED') AND i.mode = 'mock'
         FROM orders o JOIN payment_intents i ON i.order_id = o.id AND i.generation = o.generation
         WHERE o.id = $1 FOR UPDATE OF o",
    )
    .bind(order_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|_| ApiError::internal())?
    .ok_or_else(|| ApiError::not_found("Order not found"))?;
    if !eligible {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "RECONCILIATION_UNAVAILABLE",
            "Manual inquiry requires a pending or reviewed mock payment",
            false,
        ));
    }
    // Concurrent requests share a single job. A later operator may request a fresh
    // inquiry after completion. The original request remains visible in the audit log.
    let requested = sqlx::query(
        "INSERT INTO outbox_jobs (kind, business_key, payload) VALUES ($1, $2, $3)
         ON CONFLICT (kind, business_key) DO UPDATE
         SET state = 'PENDING', next_run_at = NULL, attempts = 0, created_at = statement_timestamp(),
             lease_until = NULL, updated_at = statement_timestamp()
         WHERE outbox_jobs.state IN ('COMPLETED', 'FAILED')
           AND outbox_jobs.updated_at < statement_timestamp() - interval '10 seconds'",
    )
    .bind(JobKind::AdminReconcilePayment)
    .bind(order_id.to_string())
    .bind(json!({ "order_id": order_id }))
    .execute(&mut *tx)
    .await
    .map_err(|_| ApiError::internal())?;
    if requested.rows_affected() == 1 {
        record_audit(&mut tx, &admin, "order.reconcile", order_id).await?;
    }
    tx.commit().await.map_err(|_| ApiError::internal())?;
    Ok(json_response(
        StatusCode::ACCEPTED,
        &json!({ "queued": requested.rows_affected() == 1 }),
        None,
    ))
}
