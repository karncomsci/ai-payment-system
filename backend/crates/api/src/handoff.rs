//! Support tickets are owned by a website session and assigned by an authorized operator.

use axum::{
    Router,
    extract::{Path, State},
    response::Response,
    routing::{get, post},
};
use bytes::Bytes;
use http::{HeaderMap, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

use crate::{
    admin::{authenticate, authenticate_mutation, record_audit},
    session::{
        ApiError, AppState, authenticate_web_mutation, authenticate_web_session, json_response,
    },
    web::{parse_json, parse_uuid},
};

pub(crate) fn customer_routes(state: AppState) -> Router {
    Router::new()
        .route(
            "/api/v1/handoff",
            get(customer_tickets).post(customer_request),
        )
        .with_state(state)
}

pub(crate) fn staff_routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/admin/handoff", get(staff_queue))
        .route("/api/v1/admin/handoff/{id}/claim", post(claim))
        .route("/api/v1/admin/handoff/{id}/close", post(close))
}

#[derive(FromRow, Serialize)]
struct Ticket {
    id: Uuid,
    order_id: Option<Uuid>,
    reason: String,
    state: String,
    response: Option<String>,
    updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(FromRow, Serialize)]
struct StaffTicket {
    #[sqlx(flatten)]
    #[serde(flatten)]
    ticket: Ticket,
    context: Vec<String>,
}

pub(crate) async fn open_ticket(
    connection: &mut PgConnection,
    session_id: Uuid,
    reason: &'static str,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO handoff_tickets (session_id, reason) VALUES ($1, $2)
         ON CONFLICT DO NOTHING",
    )
    .bind(session_id)
    .bind(reason)
    .execute(connection)
    .await
    .map_err(|_| ApiError::internal())?;
    Ok(())
}

async fn customer_request(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let session = authenticate_web_mutation(&state, &headers).await?;
    let mut connection = state
        .pool
        .acquire()
        .await
        .map_err(|_| ApiError::internal())?;
    open_ticket(&mut connection, session.session_id, "CUSTOMER_REQUEST").await?;
    Ok(json_response(StatusCode::ACCEPTED, &json!({}), None))
}

async fn customer_tickets(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let session = authenticate_web_session(&state, &headers).await?;
    let tickets: Vec<Ticket> = sqlx::query_as(
        "SELECT id, order_id, reason, state, response, updated_at FROM handoff_tickets
         WHERE session_id = $1 ORDER BY updated_at DESC, id DESC LIMIT 20",
    )
    .bind(session.session_id)
    .fetch_all(&state.pool)
    .await
    .map_err(|_| ApiError::internal())?;
    Ok(json_response(
        StatusCode::OK,
        &json!({ "tickets": tickets }),
        None,
    ))
}

async fn staff_queue(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let mut tx = state.pool.begin().await.map_err(|_| ApiError::internal())?;
    let admin = authenticate(&state, &headers, &mut tx).await?;
    admin.require_role("SUPPORT")?;
    let tickets: Vec<StaffTicket> = sqlx::query_as(
        "SELECT t.id, t.order_id, t.reason, t.state, t.response, t.updated_at,
                CASE WHEN t.assigned_admin_id = $1 AND t.state = 'ASSIGNED' THEN ARRAY(
                    SELECT m.body FROM chat_messages m WHERE m.session_id = t.session_id
                    ORDER BY m.created_at DESC, m.id DESC LIMIT 6
                ) ELSE ARRAY[]::text[] END AS context
         FROM handoff_tickets t
         WHERE t.state = 'OPEN' OR t.assigned_admin_id = $1
         ORDER BY (t.state = 'CLOSED'), t.updated_at DESC, t.id DESC LIMIT 100",
    )
    .bind(admin.id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|_| ApiError::internal())?;
    tx.commit().await.map_err(|_| ApiError::internal())?;
    Ok(json_response(
        StatusCode::OK,
        &json!({ "tickets": tickets }),
        None,
    ))
}

async fn claim(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let mut tx = state.pool.begin().await.map_err(|_| ApiError::internal())?;
    let admin = authenticate_mutation(&state, &headers, &mut tx).await?;
    admin.require_role("SUPPORT")?;
    let ticket = parse_uuid(&id, "id")?;
    let updated = sqlx::query(
        "UPDATE handoff_tickets SET state = 'ASSIGNED', assigned_admin_id = $2,
                                   updated_at = statement_timestamp()
         WHERE id = $1 AND state = 'OPEN'",
    )
    .bind(ticket)
    .bind(admin.id)
    .execute(&mut *tx)
    .await
    .map_err(|_| ApiError::internal())?;
    if updated.rows_affected() == 0 {
        return Err(ApiError::not_found("Open ticket not found"));
    }
    record_audit(&mut tx, &admin, "handoff.claim", ticket).await?;
    tx.commit().await.map_err(|_| ApiError::internal())?;
    Ok(json_response(StatusCode::OK, &json!({}), None))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CloseBody {
    response: String,
}

async fn close(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let mut tx = state.pool.begin().await.map_err(|_| ApiError::internal())?;
    let admin = authenticate_mutation(&state, &headers, &mut tx).await?;
    admin.require_role("SUPPORT")?;
    let ticket = parse_uuid(&id, "id")?;
    let close: CloseBody = parse_json(&body)?;
    let response = close.response.trim();
    if response.is_empty() || response.chars().count() > 500 {
        return Err(ApiError::bad_request(
            "A response of up to 500 characters is required",
        ));
    }
    let updated = sqlx::query(
        "UPDATE handoff_tickets SET state = 'CLOSED', response = $3, updated_at = statement_timestamp()
         WHERE id = $1 AND assigned_admin_id = $2 AND state = 'ASSIGNED'",
    )
    .bind(ticket)
    .bind(admin.id)
    .bind(response)
    .execute(&mut *tx)
    .await
    .map_err(|_| ApiError::internal())?;
    if updated.rows_affected() == 0 {
        return Err(ApiError::not_found("Assigned ticket not found"));
    }
    record_audit(&mut tx, &admin, "handoff.close", ticket).await?;
    tx.commit().await.map_err(|_| ApiError::internal())?;
    Ok(json_response(StatusCode::OK, &json!({}), None))
}
