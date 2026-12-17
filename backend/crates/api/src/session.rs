//! Website session cookies, Origin/CSRF enforcement, rate limiting, and OpenAPI errors.

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::{Duration as StdDuration, Instant, SystemTime, UNIX_EPOCH},
};

use ai_orchestrator::chat::Chat;
use application::identity::{ChannelBinding, Principal, Session, VerifiedIdentity};
use axum::response::{IntoResponse, Response};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use http::{HeaderMap, HeaderValue, StatusCode, header};
use infrastructure::mailer::MockReceiptMailer;
use rand::RngCore;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use crate::ApiConfig;

const SESSION_COOKIE_NAME: &str = "session";
const SESSION_TTL_HOURS: i64 = 24;
const RATE_LIMIT_WINDOW: StdDuration = StdDuration::from_secs(60);
const RATE_LIMIT_MAX_REQUESTS: usize = 120;

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub config: ApiConfig,
    pub chat: Arc<Chat<'static>>,
    pub mailer: MockReceiptMailer,
    csrf_salt: [u8; 32],
    rate_limiter: Arc<Mutex<HashMap<String, Vec<Instant>>>>,
    receipt_email_dedupe: Arc<Mutex<HashSet<(Uuid, Uuid, String)>>>,
}

impl AppState {
    pub fn new(pool: PgPool, config: ApiConfig) -> Self {
        Self::with_mailer(pool, config, MockReceiptMailer::new())
    }

    pub fn with_mailer(pool: PgPool, config: ApiConfig, mailer: MockReceiptMailer) -> Self {
        let csrf_salt = config.csrf_key.unwrap_or_else(|| {
            let mut key = [0u8; 32];
            rand::thread_rng().fill_bytes(&mut key);
            key
        });
        let chat = Chat::new(
            pool.clone(),
            include_str!("../../../../prompts/sales-agent.system.md"),
            include_str!("../../../../prompts/tool-policies.json"),
            10,
        )
        .expect("versioned storefront chat policy");
        Self {
            pool,
            config,
            chat: Arc::new(chat),
            mailer,
            csrf_salt,
            rate_limiter: Arc::new(Mutex::new(HashMap::new())),
            receipt_email_dedupe: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    /// Record a receipt email `request_id` in memory (never stores recipient email).
    /// Returns `true` if this is the first time seeing `(session_id, order_id, request_id)`.
    pub fn claim_receipt_email_request(
        &self,
        session_id: Uuid,
        order_id: Uuid,
        request_id: &str,
    ) -> bool {
        let mut set = self
            .receipt_email_dedupe
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        set.insert((session_id, order_id, request_id.to_owned()))
    }

    /// Release a `request_id` claim if mock SMTP delivery fails so a later manual retry can proceed.
    pub fn release_receipt_email_request(
        &self,
        session_id: Uuid,
        order_id: Uuid,
        request_id: &str,
    ) {
        let mut set = self
            .receipt_email_dedupe
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        set.remove(&(session_id, order_id, request_id.to_owned()));
    }

    pub fn check_rate_limit(&self, key: &str) -> Result<(), ApiError> {
        let now = Instant::now();
        let mut map = self
            .rate_limiter
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let bucket = map.entry(key.to_owned()).or_default();
        bucket.retain(|&ts| now.duration_since(ts) < RATE_LIMIT_WINDOW);
        if bucket.len() >= RATE_LIMIT_MAX_REQUESTS {
            return Err(ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "RATE_LIMITED",
                "Too many requests; please try again shortly",
                true,
            ));
        }
        bucket.push(now);
        Ok(())
    }

    pub fn derive_csrf(&self, session_id: Uuid, cookie_hash: &[u8]) -> String {
        let mut hasher = Sha256::new();
        hasher.update(b"loom-csrf-v1:");
        hasher.update(self.csrf_salt);
        hasher.update(session_id.as_bytes());
        hasher.update(cookie_hash);
        URL_SAFE_NO_PAD.encode(hasher.finalize())
    }
}

/// OpenAPI `#/components/schemas/Error` response (`additionalProperties: false`).
#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
    pub retryable: bool,
    pub correlation_id: Uuid,
}

impl ApiError {
    pub fn new(
        status: StatusCode,
        code: &'static str,
        message: impl Into<String>,
        retryable: bool,
    ) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            retryable,
            correlation_id: Uuid::new_v4(),
        }
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "INVALID_REQUEST", message, false)
    }

    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "UNAUTHENTICATED", message, false)
    }

    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, "FORBIDDEN", message, false)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, "NOT_FOUND", message, false)
    }

    pub fn internal() -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "Service temporarily unavailable",
            true,
        )
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let payload = json!({
            "code": self.code,
            "message": self.message,
            "retryable": self.retryable,
            "correlation_id": self.correlation_id.to_string(),
        });
        json_response(self.status, &payload, None)
    }
}

pub fn json_response(status: StatusCode, body: &Value, set_cookie: Option<&str>) -> Response {
    let bytes = serde_json::to_vec(body).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = (status, bytes).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Some(cookie) = set_cookie
        && let Ok(val) = HeaderValue::from_str(cookie)
    {
        response.headers_mut().insert(header::SET_COOKIE, val);
    }
    response
}

pub fn verify_origin(headers: &HeaderMap, allowed_origin: &str) -> Result<(), ApiError> {
    let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else {
        return Err(ApiError::forbidden("Origin header is required"));
    };
    if origin != allowed_origin {
        return Err(ApiError::forbidden("Origin is not allowed"));
    }
    Ok(())
}

pub fn generate_cookie_token() -> (String, [u8; 32]) {
    let mut raw = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut raw);
    let token = URL_SAFE_NO_PAD.encode(raw);
    let hash = sha256_bytes(token.as_bytes());
    (token, hash)
}

pub fn sha256_bytes(input: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(input);
    hasher.finalize().into()
}

pub fn format_session_cookie(raw_token: &str, secure: bool) -> String {
    if secure {
        format!("{SESSION_COOKIE_NAME}={raw_token}; HttpOnly; SameSite=Lax; Secure; Path=/")
    } else {
        format!("{SESSION_COOKIE_NAME}={raw_token}; HttpOnly; SameSite=Lax; Path=/")
    }
}

pub fn extract_session_cookie(headers: &HeaderMap) -> Option<String> {
    extract_cookie(headers, SESSION_COOKIE_NAME)
}

pub(crate) fn extract_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    for part in headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
    {
        let trimmed = part.trim();
        if let Some((key, value)) = trimmed.split_once('=')
            && key == name
            && !value.is_empty()
        {
            return Some(value.to_owned());
        }
    }
    None
}

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub struct AuthenticatedWebSession {
    pub session_id: Uuid,
    pub owner_id: Uuid,
    pub session_id_str: String,
    pub owner_id_str: String,
    pub csrf_token: String,
    pub expires_at: SystemTime,
}

impl AuthenticatedWebSession {
    pub fn principal(&self) -> Result<Principal<'_>, ApiError> {
        let session = Session {
            id: &self.session_id_str,
            owner_id: &self.owner_id_str,
            binding: ChannelBinding::Web,
            expires_at: self.expires_at,
        };
        session
            .authorize(
                VerifiedIdentity {
                    session_id: &self.session_id_str,
                    binding: ChannelBinding::Web,
                },
                SystemTime::now(),
            )
            .ok_or_else(|| ApiError::unauthorized("Session expired"))
    }
}

#[derive(FromRow)]
struct SessionRow {
    id: Uuid,
    owner_id: Uuid,
    cookie_hash: Vec<u8>,
    expires_at: DateTime<Utc>,
}

/// Issue a new WEB session and initial cart, returning `(csrf_token, set_cookie_header)`.
pub async fn issue_web_session(state: &AppState) -> Result<(String, String), ApiError> {
    let (raw_token, cookie_hash) = generate_cookie_token();
    let owner_id = Uuid::new_v4();

    let mut tx = state.pool.begin().await.map_err(|_| ApiError::internal())?;
    let session_id: Uuid = sqlx::query_scalar(
        "INSERT INTO sessions (owner_id, channel, cookie_hash, expires_at)
         VALUES ($1, 'WEB', $2, statement_timestamp() + make_interval(hours => $3))
         RETURNING id",
    )
    .bind(owner_id)
    .bind(cookie_hash.as_slice())
    .bind(SESSION_TTL_HOURS as i32)
    .fetch_one(&mut *tx)
    .await
    .map_err(|_| ApiError::internal())?;

    sqlx::query("INSERT INTO carts (session_id, owner_id, channel) VALUES ($1, $2, 'WEB')")
        .bind(session_id)
        .bind(owner_id)
        .execute(&mut *tx)
        .await
        .map_err(|_| ApiError::internal())?;

    tx.commit().await.map_err(|_| ApiError::internal())?;

    let csrf_token = state.derive_csrf(session_id, &cookie_hash);
    let set_cookie = format_session_cookie(&raw_token, state.config.secure_cookies);
    Ok((csrf_token, set_cookie))
}

/// Authenticate a WEB session from the `session` HttpOnly cookie.
pub async fn authenticate_web_session(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<AuthenticatedWebSession, ApiError> {
    let raw_token = extract_session_cookie(headers)
        .ok_or_else(|| ApiError::unauthorized("Missing session cookie"))?;
    let cookie_hash = sha256_bytes(raw_token.as_bytes());

    let row: Option<SessionRow> = sqlx::query_as(
        "SELECT id, owner_id, cookie_hash, expires_at
         FROM sessions
         WHERE channel = 'WEB'
           AND cookie_hash = $1
           AND expires_at > statement_timestamp()",
    )
    .bind(cookie_hash.as_slice())
    .fetch_optional(&state.pool)
    .await
    .map_err(|_| ApiError::internal())?;

    let Some(row) = row else {
        return Err(ApiError::unauthorized("Invalid or expired session"));
    };

    let expires_at = datetime_to_system_time(row.expires_at);
    let csrf_token = state.derive_csrf(row.id, &row.cookie_hash);
    let authed = AuthenticatedWebSession {
        session_id: row.id,
        owner_id: row.owner_id,
        session_id_str: row.id.to_string(),
        owner_id_str: row.owner_id.to_string(),
        csrf_token,
        expires_at,
    };
    // Verify active principal scope before granting access.
    let _ = authed.principal()?;
    state.check_rate_limit(&authed.session_id_str)?;
    Ok(authed)
}

/// Authenticate a mutating WEB request: Origin + session cookie + constant-time `X-CSRF-Token`.
pub async fn authenticate_web_mutation(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<AuthenticatedWebSession, ApiError> {
    verify_origin(headers, &state.config.allowed_origin)?;
    let session = authenticate_web_session(state, headers).await?;
    let Some(provided) = headers.get("X-CSRF-Token").and_then(|v| v.to_str().ok()) else {
        return Err(ApiError::forbidden("Missing X-CSRF-Token header"));
    };
    if !constant_time_eq(provided.as_bytes(), session.csrf_token.as_bytes()) {
        return Err(ApiError::forbidden("Invalid X-CSRF-Token"));
    }
    Ok(session)
}

fn datetime_to_system_time(dt: DateTime<Utc>) -> SystemTime {
    let secs = dt.timestamp();
    let nanos = dt.timestamp_subsec_nanos();
    if secs >= 0 {
        UNIX_EPOCH + StdDuration::new(secs as u64, nanos)
    } else {
        UNIX_EPOCH
    }
}
