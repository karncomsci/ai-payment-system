//! Authenticated Server-Sent Events (SSE) with `Last-Event-ID` replay (T029).
//!
//! Safety invariants (`contracts/channels.md`):
//! - Verifies session ownership before querying or emitting any event.
//! - Serializes `session_events.sequence` per session on commit.
//! - Replays strictly `sequence > Last-Event-ID` without duplicate IDs and without re-POSTing.
//! - Never embeds payment URLs or secrets in SSE payloads; clients read full payment details
//!   via `GET /api/v1/orders/{order_id}/payment`.

use std::{
    convert::Infallible,
    fmt::Write as _,
    time::{Duration, Instant, SystemTime},
};

use axum::{
    body::Body,
    extract::State,
    response::{IntoResponse, Response},
};
use bytes::Bytes;
use futures_util::{StreamExt, stream};
use http::{HeaderMap, HeaderValue, StatusCode, header};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection, PgPool};
use uuid::Uuid;

use crate::session::{ApiError, AppState, authenticate_web_session};

const MAX_REPLAY_EVENTS: i64 = 100;

/// Append a durable, sequentially-ordered event for one session.
pub async fn append_session_event(
    pool: &PgPool,
    session_id: Uuid,
    kind: &str,
    resource_ref: Option<&str>,
    correlation_id: Uuid,
    payload: &Value,
) -> Result<i64, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let sequence = append_event(
        &mut tx,
        session_id,
        kind,
        resource_ref,
        correlation_id,
        payload,
    )
    .await?;
    tx.commit().await?;
    Ok(sequence)
}

pub(crate) async fn append_event(
    connection: &mut PgConnection,
    session_id: Uuid,
    kind: &str,
    resource_ref: Option<&str>,
    correlation_id: Uuid,
    payload: &Value,
) -> Result<i64, sqlx::Error> {
    // Updating the session serializes writers until commit, including chat clears.
    let sequence: i64 = sqlx::query_scalar(
        "UPDATE sessions SET last_event_sequence = last_event_sequence + 1
         WHERE id = $1 RETURNING last_event_sequence",
    )
    .bind(session_id)
    .fetch_one(&mut *connection)
    .await?;

    sqlx::query_scalar(
        "INSERT INTO session_events
            (session_id, kind, sequence, resource_ref, correlation_id, payload)
         VALUES (
             $1,
             $2,
             $6,
             $3,
             $4,
             $5
         )
         RETURNING sequence",
    )
    .bind(session_id)
    .bind(kind)
    .bind(resource_ref)
    .bind(correlation_id)
    .bind(payload)
    .bind(sequence)
    .fetch_one(connection)
    .await
}

#[derive(FromRow)]
struct SessionEventRow {
    sequence: i64,
    kind: String,
    payload: Value,
}

/// `GET /api/v1/events` (`events` operation in `contracts/openapi.yaml`).
pub async fn sse_events(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let session = authenticate_web_session(&state, &headers).await?;

    let last_event_id: Option<i64> = headers
        .get("Last-Event-ID")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|raw| raw.parse::<i64>().ok())
        .filter(|&n| n >= 0);

    // Check if the requested cursor is older than our retained window (snapshot fallback).
    let mut body = String::from("retry: 1500\n\n");

    let rows: Vec<SessionEventRow> = if let Some(cursor) = last_event_id {
        let min_seq: Option<i64> =
            sqlx::query_scalar("SELECT MIN(sequence) FROM session_events WHERE session_id = $1")
                .bind(session.session_id)
                .fetch_one(&state.pool)
                .await
                .map_err(|_| ApiError::internal())?;

        if let Some(oldest) = min_seq
            && cursor > 0
            && cursor.saturating_add(1) < oldest
        {
            let _ = writeln!(
                body,
                "event: snapshot.required\ndata: {}\n",
                json!({ "reason": "cursor_expired" })
            );
        }

        sqlx::query_as(
            "SELECT sequence, kind, payload
             FROM session_events
             WHERE session_id = $1 AND sequence > $2
             ORDER BY sequence ASC
             LIMIT $3",
        )
        .bind(session.session_id)
        .bind(cursor)
        .bind(MAX_REPLAY_EVENTS)
        .fetch_all(&state.pool)
        .await
        .map_err(|_| ApiError::internal())?
    } else {
        sqlx::query_as(
            "SELECT sequence, kind, payload
             FROM session_events
             WHERE session_id = $1
             ORDER BY sequence ASC
             LIMIT $2",
        )
        .bind(session.session_id)
        .bind(MAX_REPLAY_EVENTS)
        .fetch_all(&state.pool)
        .await
        .map_err(|_| ApiError::internal())?
    };

    let mut cursor = last_event_id.unwrap_or_default();
    for row in rows {
        cursor = row.sequence;
        write_event(&mut body, row);
    }

    let live = headers
        .get(header::ACCEPT)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|accept| {
            accept
                .split(',')
                .any(|kind| kind.trim() == "text/event-stream")
        });
    let body = if live {
        let permit = state.try_acquire_sse(session.session_id)?;
        let initial = stream::once(async move { Ok::<_, Infallible>(Bytes::from(body)) });
        let next = stream::unfold(
            (state.pool, cursor, permit),
            move |(pool, mut cursor, permit)| async move {
                let heartbeat = Instant::now();
                while SystemTime::now() < session.expires_at {
                    tokio::time::sleep(Duration::from_millis(350)).await;
                    let rows: Vec<SessionEventRow> = sqlx::query_as(
                        "SELECT sequence, kind, payload FROM session_events
                         WHERE session_id = $1 AND sequence > $2 ORDER BY sequence LIMIT $3",
                    )
                    .bind(session.session_id)
                    .bind(cursor)
                    .bind(MAX_REPLAY_EVENTS)
                    .fetch_all(&pool)
                    .await
                    .ok()?;
                    if !rows.is_empty() {
                        let mut chunk = String::new();
                        for row in rows {
                            cursor = row.sequence;
                            write_event(&mut chunk, row);
                        }
                        return Some((Ok(Bytes::from(chunk)), (pool, cursor, permit)));
                    }
                    if heartbeat.elapsed() >= Duration::from_secs(15) {
                        return Some((
                            Ok(Bytes::from_static(b": keepalive\n\n")),
                            (pool, cursor, permit),
                        ));
                    }
                }
                None
            },
        );
        Body::from_stream(initial.chain(next))
    } else {
        Body::from(body)
    };
    let mut response = (StatusCode::OK, body).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream; charset=utf-8"),
    );
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache, no-store"),
    );
    response
        .headers_mut()
        .insert("X-Accel-Buffering", HeaderValue::from_static("no"));
    Ok(response)
}

fn write_event(body: &mut String, row: SessionEventRow) {
    let data = serde_json::to_string(&row.payload).unwrap_or_else(|_| "{}".into());
    let _ = writeln!(
        body,
        "id: {}\nevent: {}\ndata: {}\n",
        row.sequence, row.kind, data
    );
}
