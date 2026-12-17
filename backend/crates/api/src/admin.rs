//! Admin authentication and authorization, isolated from customer sessions.

mod catalog;
mod orders;

use axum::{
    Router,
    extract::{DefaultBodyLimit, State},
    response::Response,
    routing::{get, post},
};
use bytes::Bytes;
use http::{HeaderMap, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection, PgPool};
use uuid::Uuid;

use crate::session::{
    ApiError, AppState, constant_time_eq, extract_cookie, generate_cookie_token, json_response,
    sha256_bytes, verify_origin,
};
use crate::web::parse_json;

const ADMIN_COOKIE: &str = "admin_session";
const SESSION_SECONDS: i32 = 8 * 60 * 60;

pub(crate) fn routes(state: AppState) -> Router {
    Router::new()
        .route("/api/v1/admin/login", post(login))
        .route("/api/v1/admin/session", get(session).delete(logout))
        .route("/api/v1/admin/audit", get(audit_history))
        .merge(catalog::routes())
        .merge(orders::routes())
        .merge(crate::assistant_settings::routes())
        .merge(crate::handoff::staff_routes())
        .layer(DefaultBodyLimit::max(16 * 1024))
        .with_state(state)
}

fn valid_handle(handle: &str) -> bool {
    (3..=50).contains(&handle.len())
        && handle.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
        })
}

/// Provision a named account with a generated credential. Existing accounts cannot be replaced.
pub async fn provision(
    pool: &PgPool,
    handle: &str,
    role: &str,
) -> Result<String, Box<dyn std::error::Error>> {
    if !valid_handle(handle) {
        return Err("Invalid admin handle".into());
    }
    if !matches!(role, "OWNER" | "CATALOG" | "OPERATIONS" | "SUPPORT") {
        return Err("Expected OWNER, CATALOG, OPERATIONS or SUPPORT".into());
    }
    let (credential, hash) = generate_cookie_token();
    sqlx::query("INSERT INTO admin_users (handle, role, credential_hash) VALUES ($1, $2, $3)")
        .bind(handle)
        .bind(role)
        .bind(hash.as_slice())
        .execute(pool)
        .await
        .map_err(|error| match error.as_database_error() {
            Some(database) if database.is_unique_violation() => "Admin already exists",
            _ => "Could not provision admin",
        })?;
    Ok(credential)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LoginBody {
    handle: String,
    credential: String,
}

#[derive(FromRow)]
pub(super) struct Admin {
    pub(super) id: Uuid,
    session_id: Uuid,
    handle: String,
    role: String,
    token_hash: Vec<u8>,
}

impl Admin {
    pub(super) fn require_role(&self, role: &str) -> Result<(), ApiError> {
        if self.role == "OWNER" || self.role == role {
            Ok(())
        } else {
            Err(ApiError::forbidden("Admin permission required"))
        }
    }

    fn session_json(&self, state: &AppState) -> Value {
        json!({
            "handle": self.handle,
            "role": self.role,
            "csrf_token": state.derive_csrf(self.session_id, &self.token_hash),
        })
    }
}

async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    verify_origin(&headers, &state.config.allowed_origin)?;
    state.check_rate_limit("admin-login")?;
    let body: LoginBody = parse_json(&body)?;
    let invalid = || ApiError::unauthorized("Invalid admin credentials");
    if !valid_handle(&body.handle) || body.credential.len() != 43 {
        return Err(invalid());
    }

    let hash = sha256_bytes(body.credential.as_bytes());
    let (token, token_hash) = generate_cookie_token();
    let mut tx = state.pool.begin().await.map_err(|_| ApiError::internal())?;
    let admin: Admin = sqlx::query_as(
        "WITH account AS (
             SELECT id, handle, role FROM admin_users
             WHERE handle = $1 AND credential_hash = $2 AND enabled
             FOR SHARE
         ), issued AS (
             INSERT INTO admin_sessions (admin_id, token_hash, expires_at)
             SELECT id, $3, statement_timestamp() + make_interval(secs => $4) FROM account
             RETURNING id, token_hash
         )
         SELECT account.id, account.handle, account.role, issued.id AS session_id, issued.token_hash
         FROM account CROSS JOIN issued",
    )
    .bind(body.handle)
    .bind(hash.as_slice())
    .bind(token_hash.as_slice())
    .bind(f64::from(SESSION_SECONDS))
    .fetch_optional(&mut *tx)
    .await
    .map_err(|_| ApiError::internal())?
    .ok_or_else(invalid)?;
    record_audit(&mut tx, &admin, "admin.login", admin.session_id).await?;
    tx.commit().await.map_err(|_| ApiError::internal())?;
    let cookie = format_cookie(&token, SESSION_SECONDS, state.config.secure_cookies);
    Ok(json_response(
        StatusCode::OK,
        &admin.session_json(&state),
        Some(&cookie),
    ))
}

async fn session(State(state): State<AppState>, headers: HeaderMap) -> Result<Response, ApiError> {
    let mut connection = state
        .pool
        .acquire()
        .await
        .map_err(|_| ApiError::internal())?;
    let admin = authenticate(&state, &headers, &mut connection).await?;
    Ok(json_response(
        StatusCode::OK,
        &admin.session_json(&state),
        None,
    ))
}

async fn logout(State(state): State<AppState>, headers: HeaderMap) -> Result<Response, ApiError> {
    let mut tx = state.pool.begin().await.map_err(|_| ApiError::internal())?;
    // Take the same session row lock used for authorized mutations before deleting it.
    let admin = authenticate_mutation(&state, &headers, &mut tx).await?;
    let deleted = sqlx::query("DELETE FROM admin_sessions WHERE id = $1")
        .bind(admin.session_id)
        .execute(&mut *tx)
        .await
        .map_err(|_| ApiError::internal())?;
    if deleted.rows_affected() == 1 {
        record_audit(&mut tx, &admin, "admin.logout", admin.session_id).await?;
    }
    tx.commit().await.map_err(|_| ApiError::internal())?;
    let cookie = format_cookie("", 0, state.config.secure_cookies);
    Ok(json_response(StatusCode::OK, &json!({}), Some(&cookie)))
}

fn format_cookie(token: &str, max_age: i32, secure: bool) -> String {
    let secure = if secure { "; Secure" } else { "" };
    format!(
        "{ADMIN_COOKIE}={token}; HttpOnly; SameSite=Strict; Path=/api/v1/admin; Max-Age={max_age}{secure}"
    )
}

pub(super) async fn authenticate(
    state: &AppState,
    headers: &HeaderMap,
    connection: &mut PgConnection,
) -> Result<Admin, ApiError> {
    let token = extract_cookie(headers, ADMIN_COOKIE)
        .filter(|token| token.len() == 43)
        .ok_or_else(|| ApiError::unauthorized("Admin session required"))?;
    let hash = sha256_bytes(token.as_bytes());
    let admin: Admin = sqlx::query_as(
        "WITH locked AS MATERIALIZED (
             SELECT a.id, a.handle, a.role, s.id AS session_id, s.token_hash, s.expires_at
             FROM admin_sessions s JOIN admin_users a ON s.admin_id = a.id
             WHERE s.token_hash = $1 AND a.enabled
             FOR SHARE OF a FOR UPDATE OF s
         )
         SELECT id, handle, role, session_id, token_hash FROM locked
         WHERE expires_at > clock_timestamp()",
    )
    .bind(hash.as_slice())
    .fetch_optional(connection)
    .await
    .map_err(|_| ApiError::internal())?
    .ok_or_else(|| ApiError::unauthorized("Invalid or expired admin session"))?;
    state.check_rate_limit(&format!("admin:{}", admin.id))?;
    Ok(admin)
}

pub(super) async fn authenticate_mutation(
    state: &AppState,
    headers: &HeaderMap,
    connection: &mut PgConnection,
) -> Result<Admin, ApiError> {
    verify_origin(headers, &state.config.allowed_origin)?;
    let admin = authenticate(state, headers, connection).await?;
    let expected = state.derive_csrf(admin.session_id, &admin.token_hash);
    let supplied = headers
        .get("X-CSRF-Token")
        .map_or(&[][..], |value| value.as_bytes());
    if !constant_time_eq(supplied, expected.as_bytes()) {
        return Err(ApiError::forbidden("Invalid X-CSRF-Token"));
    }
    Ok(admin)
}

pub(super) async fn record_audit(
    connection: &mut PgConnection,
    admin: &Admin,
    action: &str,
    target: impl ToString,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO audit_logs (correlation_id, actor_type, actor_id, action,
                                 resource_type, resource_id, details)
         VALUES ($1, 'ADMIN', $2, $3, split_part($3, '.', 1), $4, $5)",
    )
    .bind(Uuid::new_v4())
    .bind(admin.id.to_string())
    .bind(action)
    .bind(target.to_string())
    .bind(json!({ "handle": admin.handle, "role": admin.role }))
    .execute(connection)
    .await
    .map_err(|_| ApiError::internal())?;
    Ok(())
}

#[derive(FromRow, Serialize)]
struct AuditEntry {
    correlation_id: Uuid,
    actor_handle: String,
    actor_role: String,
    action: String,
    target_ref: String,
    created_at: chrono::DateTime<chrono::Utc>,
}

async fn audit_history(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let mut tx = state.pool.begin().await.map_err(|_| ApiError::internal())?;
    authenticate(&state, &headers, &mut tx)
        .await?
        .require_role("OWNER")?;
    let entries: Vec<AuditEntry> = sqlx::query_as(
        "SELECT correlation_id, details->>'handle' AS actor_handle, details->>'role' AS actor_role,
                action, resource_id AS target_ref, created_at
         FROM audit_logs WHERE actor_type = 'ADMIN' ORDER BY created_at DESC, id DESC LIMIT 100",
    )
    .fetch_all(&mut *tx)
    .await
    .map_err(|_| ApiError::internal())?;
    tx.commit().await.map_err(|_| ApiError::internal())?;
    Ok(json_response(
        StatusCode::OK,
        &json!({ "entries": entries }),
        None,
    ))
}
