//! Admin authentication and authorization, isolated from customer sessions.

mod catalog;
mod orders;

use axum::{
    Router,
    extract::{DefaultBodyLimit, State},
    response::Response,
    routing::{get, post},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use bytes::Bytes;
use hmac::{Hmac, Mac};
use http::{HeaderMap, StatusCode};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::Sha256;
use sqlx::{FromRow, PgConnection, PgPool};
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::session::{
    ApiError, AppState, client_rate_key, constant_time_eq, extract_cookie, generate_cookie_token,
    json_response, require_csrf_header, sha256_bytes, verify_origin,
};
use crate::web::parse_json;

const ADMIN_COOKIE: &str = "admin_session";
const SESSION_SECONDS: i32 = 8 * 60 * 60;
const PASSWORD_ITERATIONS: u32 = 600_000;
const PASSWORD_MIN_LEN: usize = 8;
const PASSWORD_MAX_LEN: usize = 128;
const ADMIN_LOGIN_CLIENT_LIMIT: usize = 60;
const ADMIN_LOGIN_HANDLE_LIMIT: usize = 20;
const ADMIN_LOGIN_GLOBAL_LIMIT: usize = 300;
const MAX_CONCURRENT_PASSWORD_HASHES: usize = 4;
const DUMMY_PASSWORD_SALT: &[u8] = b"loom-admin-login-dummy-salt";
type HmacSha256 = Hmac<Sha256>;
static PASSWORD_HASH_SEMAPHORE: Semaphore = Semaphore::const_new(MAX_CONCURRENT_PASSWORD_HASHES);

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

fn pbkdf2_sha256(password: &[u8], salt: &[u8], iterations: u32) -> [u8; 32] {
    let mut mac = HmacSha256::new_from_slice(password).expect("HMAC accepts any key size");
    mac.update(salt);
    mac.update(&1u32.to_be_bytes());
    let mut block: [u8; 32] = mac.finalize().into_bytes().into();
    let mut output = block;
    for _ in 1..iterations {
        let mut mac = HmacSha256::new_from_slice(password).expect("HMAC accepts any key size");
        mac.update(&block);
        block = mac.finalize().into_bytes().into();
        for (left, right) in output.iter_mut().zip(block.iter()) {
            *left ^= right;
        }
    }
    output
}

pub fn validate_password(password: &str) -> Result<(), &'static str> {
    if password.len() < PASSWORD_MIN_LEN || password.len() > PASSWORD_MAX_LEN {
        return Err("Password must be 8 to 128 characters");
    }
    Ok(())
}

/// Hash an admin password with a random salt for storage. Returns `pbkdf2_sha256$iterations$salt$hash`.
pub fn hash_password(password: &str) -> Result<String, &'static str> {
    validate_password(password)?;
    let mut salt = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut salt);
    let hash = pbkdf2_sha256(password.as_bytes(), &salt, PASSWORD_ITERATIONS);
    Ok(format!(
        "pbkdf2_sha256${PASSWORD_ITERATIONS}${}${}",
        URL_SAFE_NO_PAD.encode(salt),
        URL_SAFE_NO_PAD.encode(hash)
    ))
}

pub fn verify_password(password: &str, stored: &str) -> bool {
    let Some(iterations) = pbkdf2_iterations(stored) else {
        return false;
    };
    let mut parts = stored.split('$');
    let (Some("pbkdf2_sha256"), Some(_), Some(salt), Some(expected), None) = (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) else {
        return false;
    };
    let (Ok(salt), Ok(expected)) = (
        URL_SAFE_NO_PAD.decode(salt),
        URL_SAFE_NO_PAD.decode(expected),
    ) else {
        return false;
    };
    if expected.len() != 32 || salt.is_empty() || password.len() > 1024 {
        return false;
    }
    let actual = pbkdf2_sha256(password.as_bytes(), &salt, iterations);
    constant_time_eq(&actual, &expected)
}

fn pbkdf2_iterations(stored: &str) -> Option<u32> {
    let mut parts = stored.split('$');
    if parts.next() != Some("pbkdf2_sha256") {
        return None;
    }
    let iterations = parts.next()?.parse::<u32>().ok()?;
    (1..=2_000_000).contains(&iterations).then_some(iterations)
}

/// Set a normal password for an existing Admin account, retire any old generated
/// credential, and revoke all of that account's existing admin sessions.
pub async fn set_admin_password(
    pool: &PgPool,
    handle: &str,
    password: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    if !valid_handle(handle) {
        return Err("Invalid admin handle".into());
    }
    let password_hash = hash_password(password)?;
    let (_, retired_hash) = generate_cookie_token();
    let mut tx = pool.begin().await?;
    let updated = sqlx::query(
        "UPDATE admin_users SET password_hash = $1, credential_hash = $2 WHERE handle = $3",
    )
    .bind(password_hash)
    .bind(retired_hash.as_slice())
    .bind(handle)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if updated != 1 {
        return Err("Admin does not exist".into());
    }
    sqlx::query(
        "DELETE FROM admin_sessions
         WHERE admin_id = (SELECT id FROM admin_users WHERE handle = $1)",
    )
    .bind(handle)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Ensure an admin account from fixed environment credentials exists and uses that password.
pub async fn ensure_env_admin(
    pool: &PgPool,
    handle: &str,
    password: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    if !valid_handle(handle) {
        return Err("Invalid admin handle".into());
    }
    validate_password(password)?;
    match provision(pool, handle, "OWNER").await {
        Ok(_) => {}
        Err(error) if error.to_string() == "Admin already exists" => {}
        Err(error) => return Err(error),
    }
    set_admin_password(pool, handle, password).await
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
    let (password, _) = generate_cookie_token();
    let password_hash = hash_password(&password)?;
    // The legacy bearer-credential hash stays random and unusable so the column
    // remains non-null and login accepts passwords only.
    let (_, retired_hash) = generate_cookie_token();
    sqlx::query(
        "INSERT INTO admin_users (handle, role, credential_hash, password_hash)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(handle)
    .bind(role)
    .bind(retired_hash.as_slice())
    .bind(password_hash)
    .execute(pool)
    .await
    .map_err(|error| match error.as_database_error() {
        Some(database) if database.is_unique_violation() => "Admin already exists",
        _ => "Could not provision admin",
    })?;
    Ok(password)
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
    pub(super) session_id: Uuid,
    pub(super) handle: String,
    pub(super) role: String,
    pub(super) token_hash: Vec<u8>,
}

#[derive(FromRow)]
struct LoginAccount {
    id: Uuid,
    handle: String,
    role: String,
    password_hash: Option<String>,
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
    let client = client_rate_key(&headers);
    state.check_rate_limit_with(
        &format!("admin-login:client:{client}"),
        ADMIN_LOGIN_CLIENT_LIMIT,
    )?;
    state.check_rate_limit_with("admin-login:global", ADMIN_LOGIN_GLOBAL_LIMIT)?;
    let body: LoginBody = parse_json(&body)?;
    let invalid = || ApiError::unauthorized("Invalid admin credentials");
    if !valid_handle(&body.handle) || body.credential.is_empty() || body.credential.len() > 128 {
        return Err(invalid());
    }
    state.check_rate_limit_with(
        &format!("admin-login:handle:{}", body.handle),
        ADMIN_LOGIN_HANDLE_LIMIT,
    )?;

    let account: Option<LoginAccount> = sqlx::query_as(
        "SELECT id, handle, role, password_hash
         FROM admin_users WHERE handle = $1 AND enabled",
    )
    .bind(&body.handle)
    .fetch_optional(&state.pool)
    .await
    .map_err(|_| ApiError::internal())?;

    let stored_hash = account.as_ref().and_then(|acc| acc.password_hash.clone());
    let credential = body.credential;
    let (password_ok, rehashed) = {
        let _permit = PASSWORD_HASH_SEMAPHORE
            .acquire()
            .await
            .map_err(|_| ApiError::internal())?;
        tokio::task::spawn_blocking(move || match stored_hash.as_deref() {
            Some(stored) => {
                let ok = verify_password(&credential, stored);
                let rehashed = if ok
                    && pbkdf2_iterations(stored)
                        .is_some_and(|iterations| iterations < PASSWORD_ITERATIONS)
                {
                    hash_password(&credential).ok()
                } else {
                    None
                };
                (ok, rehashed)
            }
            None => {
                // Equalize password-hashing work for unknown handles or missing hashes
                // to avoid username enumeration.
                let _ = pbkdf2_sha256(
                    credential.as_bytes(),
                    DUMMY_PASSWORD_SALT,
                    PASSWORD_ITERATIONS,
                );
                (false, None)
            }
        })
        .await
        .map_err(|_| ApiError::internal())?
    };

    let Some(account) = account else {
        return Err(invalid());
    };
    if !password_ok {
        return Err(invalid());
    }

    let (token, token_hash) = generate_cookie_token();
    let mut tx = state.pool.begin().await.map_err(|_| ApiError::internal())?;
    let active_account: Option<LoginAccount> = sqlx::query_as(
        "SELECT id, handle, role, password_hash
         FROM admin_users WHERE id = $1 AND enabled FOR SHARE",
    )
    .bind(account.id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|_| ApiError::internal())?;
    let Some(account) = active_account else {
        return Err(invalid());
    };
    if let Some(rehashed) = rehashed {
        sqlx::query("UPDATE admin_users SET password_hash = $1 WHERE id = $2")
            .bind(rehashed)
            .bind(account.id)
            .execute(&mut *tx)
            .await
            .map_err(|_| ApiError::internal())?;
    }
    let session_id: Uuid = sqlx::query_scalar(
        "INSERT INTO admin_sessions (admin_id, token_hash, expires_at)
         VALUES ($1, $2, statement_timestamp() + make_interval(secs => $3))
         RETURNING id",
    )
    .bind(account.id)
    .bind(token_hash.as_slice())
    .bind(f64::from(SESSION_SECONDS))
    .fetch_one(&mut *tx)
    .await
    .map_err(|_| ApiError::internal())?;
    let admin = Admin {
        id: account.id,
        session_id,
        handle: account.handle,
        role: account.role,
        token_hash: token_hash.to_vec(),
    };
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
    require_csrf_header(headers, &expected)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pbkdf2_sha256_matches_known_vector() {
        let digest = pbkdf2_sha256(b"password", b"salt", 1);
        assert_eq!(
            URL_SAFE_NO_PAD.encode(digest),
            "Eg-2z_z4syxD5yJSVsT4N6hlSMkszDVICAWYfLcL4Xs"
        );
    }

    #[test]
    fn hashes_and_verifies_passwords() {
        let password = "correct horse battery staple";
        let stored = hash_password(password).unwrap();
        assert!(stored.starts_with("pbkdf2_sha256$"));
        assert!(!stored.contains(password));
        assert_ne!(stored, hash_password(password).unwrap());
        assert!(verify_password(password, &stored));
        assert!(!verify_password("wrong password", &stored));
    }

    #[test]
    fn rejects_invalid_passwords_and_malformed_hashes() {
        assert!(validate_password("short").is_err());
        assert!(validate_password("12345678").is_ok());
        assert!(validate_password(&"a".repeat(129)).is_err());
        assert!(!verify_password("anything", "not-a-hash"));
        assert!(!verify_password(
            "anything",
            "pbkdf2_sha256$0$c2FsdA$aGFzaA"
        ));
        assert!(!verify_password(
            "anything",
            "pbkdf2_sha256$210000$c2FsdA$dG9vLXNob3J0"
        ));
    }
}
