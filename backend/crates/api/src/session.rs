//! Website session cookies, Origin/CSRF enforcement, rate limiting, and OpenAPI errors.

use std::{
    collections::{HashMap, VecDeque},
    hash::Hash,
    sync::{Arc, Mutex},
    time::{Duration as StdDuration, Instant, SystemTime, UNIX_EPOCH},
};

use ai_orchestrator::chat::Chat;
use application::identity::{ChannelBinding, Principal, Session, VerifiedIdentity};
use axum::response::{IntoResponse, Response};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use http::{HeaderMap, HeaderValue, StatusCode, header};
use infrastructure::mailer::MockReceiptMailer;
use rand::RngCore;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use crate::ApiConfig;

type HmacSha256 = Hmac<Sha256>;

const SESSION_COOKIE_NAME: &str = "session";
const SESSION_TTL_HOURS: i64 = 24;
const RATE_LIMIT_WINDOW: StdDuration = StdDuration::from_secs(60);
const RATE_LIMIT_MAX_REQUESTS: usize = 120;
const RATE_LIMIT_MAX_BUCKETS: usize = 4096;
const RATE_LIMIT_PRUNE_EVERY: u32 = 256;
const MAX_SSE_TOTAL: usize = 256;
const MAX_SSE_PER_SESSION: usize = 4;
const RECEIPT_DEDUPE_TTL: StdDuration = StdDuration::from_secs(60 * 60);
const RECEIPT_DEDUPE_MAX_ENTRIES: usize = 4096;

/// In-memory fixed-size sliding-window limiter bounded so abandoned keys cannot grow memory forever.
struct SlidingWindowLimiter {
    buckets: HashMap<String, VecDeque<Instant>>,
    calls_since_prune: u32,
}

impl SlidingWindowLimiter {
    fn new() -> Self {
        Self {
            buckets: HashMap::new(),
            calls_since_prune: 0,
        }
    }

    fn check(&mut self, key: &str, limit: usize, window: StdDuration, now: Instant) -> bool {
        self.calls_since_prune = self.calls_since_prune.saturating_add(1);
        if self.calls_since_prune >= RATE_LIMIT_PRUNE_EVERY {
            self.prune(now, window);
        }
        if !self.buckets.contains_key(key) && self.buckets.len() >= RATE_LIMIT_MAX_BUCKETS {
            self.evict_oldest_bucket();
        }
        let bucket = self.buckets.entry(key.to_owned()).or_default();
        Self::drop_expired(bucket, now, window);
        if bucket.len() >= limit {
            return false;
        }
        bucket.push_back(now);
        true
    }

    fn prune(&mut self, now: Instant, window: StdDuration) {
        self.calls_since_prune = 0;
        self.buckets.retain(|_, bucket| {
            Self::drop_expired(bucket, now, window);
            !bucket.is_empty()
        });
    }

    fn drop_expired(bucket: &mut VecDeque<Instant>, now: Instant, window: StdDuration) {
        while bucket
            .front()
            .is_some_and(|seen| now.saturating_duration_since(*seen) >= window)
        {
            bucket.pop_front();
        }
    }

    fn evict_oldest_bucket(&mut self) {
        if let Some(key) = self
            .buckets
            .iter()
            .min_by_key(|(_, bucket)| bucket.back().copied())
            .map(|(key, _)| key.clone())
        {
            self.buckets.remove(&key);
        }
    }

    #[cfg(test)]
    fn bucket_count(&self) -> usize {
        self.buckets.len()
    }
}

/// Bounded TTL set used to collapse duplicate receipt-email requests without storing email addresses.
struct TtlDedupeSet<T> {
    entries: HashMap<T, Instant>,
    ttl: StdDuration,
    max_entries: usize,
}

impl<T: Eq + Hash + Clone> TtlDedupeSet<T> {
    fn new(ttl: StdDuration, max_entries: usize) -> Self {
        Self {
            entries: HashMap::new(),
            ttl,
            max_entries,
        }
    }

    fn claim(&mut self, key: T, now: Instant) -> bool {
        if let Some(seen) = self.entries.get(&key) {
            if now.saturating_duration_since(*seen) < self.ttl {
                return false;
            }
            self.entries.remove(&key);
        }
        if self.entries.len() >= self.max_entries {
            let ttl = self.ttl;
            self.entries
                .retain(|_, seen| now.saturating_duration_since(*seen) < ttl);
        }
        if self.entries.len() >= self.max_entries
            && let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, seen)| **seen)
                .map(|(key, _)| key.clone())
        {
            self.entries.remove(&oldest);
        }
        self.entries.insert(key, now);
        true
    }

    fn release(&mut self, key: &T) {
        self.entries.remove(key);
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }
}

#[derive(Default)]
struct SseSlots {
    total: usize,
    per_session: HashMap<Uuid, usize>,
}

impl SseSlots {
    fn try_acquire(&mut self, session_id: Uuid) -> bool {
        let active = self.per_session.get(&session_id).copied().unwrap_or(0);
        if self.total >= MAX_SSE_TOTAL || active >= MAX_SSE_PER_SESSION {
            return false;
        }
        self.total += 1;
        *self.per_session.entry(session_id).or_insert(0) += 1;
        true
    }

    fn release(&mut self, session_id: Uuid) {
        self.total = self.total.saturating_sub(1);
        if let Some(active) = self.per_session.get_mut(&session_id) {
            *active = active.saturating_sub(1);
            if *active == 0 {
                self.per_session.remove(&session_id);
            }
        }
    }
}

/// RAII permit for one live SSE response; dropping the stream releases the slot.
pub struct SsePermit {
    session_id: Uuid,
    slots: Arc<Mutex<SseSlots>>,
}

impl Drop for SsePermit {
    fn drop(&mut self) {
        let mut slots = self
            .slots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        slots.release(self.session_id);
    }
}

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub config: ApiConfig,
    pub chat: Arc<Chat<'static>>,
    pub mailer: MockReceiptMailer,
    csrf_salt: [u8; 32],
    rate_limiter: Arc<Mutex<SlidingWindowLimiter>>,
    sse_slots: Arc<Mutex<SseSlots>>,
    receipt_email_dedupe: Arc<Mutex<TtlDedupeSet<(Uuid, Uuid, String)>>>,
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
        let mut chat = Chat::new(
            pool.clone(),
            include_str!("../../../../prompts/sales-agent.system.md"),
            include_str!("../../../../prompts/tool-policies.json"),
            10,
        )
        .expect("versioned storefront chat policy");
        let mcp_bin = std::env::var("MCP_SERVER_BIN")
            .ok()
            .map(std::path::PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| {
                let candidate = std::env::current_exe()
                    .ok()?
                    .parent()?
                    .join(if cfg!(windows) {
                        "mcp-server.exe"
                    } else {
                        "mcp-server"
                    });
                candidate.is_file().then_some(candidate)
            })
            .or_else(|| {
                let candidate = std::path::PathBuf::from(if cfg!(windows) {
                    "/usr/local/bin/mcp-server.exe"
                } else {
                    "/usr/local/bin/mcp-server"
                });
                candidate.is_file().then_some(candidate)
            });
        let catalog_db_url = std::env::var("MCP_CATALOG_DATABASE_URL")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .or_else(|| {
                std::env::var("DATABASE_URL")
                    .ok()
                    .filter(|value| !value.trim().is_empty())
            });
        if let (Some(bin), Some(url)) = (mcp_bin, catalog_db_url) {
            chat.enable_mcp(bin, url);
        }
        Self {
            pool,
            config,
            chat: Arc::new(chat),
            mailer,
            csrf_salt,
            rate_limiter: Arc::new(Mutex::new(SlidingWindowLimiter::new())),
            sse_slots: Arc::new(Mutex::new(SseSlots::default())),
            receipt_email_dedupe: Arc::new(Mutex::new(TtlDedupeSet::new(
                RECEIPT_DEDUPE_TTL,
                RECEIPT_DEDUPE_MAX_ENTRIES,
            ))),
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
        set.claim(
            (session_id, order_id, request_id.to_owned()),
            Instant::now(),
        )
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
        set.release(&(session_id, order_id, request_id.to_owned()));
    }

    pub fn check_rate_limit(&self, key: &str) -> Result<(), ApiError> {
        self.check_rate_limit_with(key, RATE_LIMIT_MAX_REQUESTS)
    }

    pub fn check_rate_limit_with(&self, key: &str, limit: usize) -> Result<(), ApiError> {
        let mut limiter = self
            .rate_limiter
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !limiter.check(key, limit.max(1), RATE_LIMIT_WINDOW, Instant::now()) {
            return Err(ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "RATE_LIMITED",
                "Too many requests; please try again shortly",
                true,
            ));
        }
        Ok(())
    }

    pub fn try_acquire_sse(&self, session_id: Uuid) -> Result<SsePermit, ApiError> {
        let mut slots = self
            .sse_slots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !slots.try_acquire(session_id) {
            return Err(ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "RATE_LIMITED",
                "Too many concurrent event streams",
                true,
            ));
        }
        drop(slots);
        Ok(SsePermit {
            session_id,
            slots: Arc::clone(&self.sse_slots),
        })
    }

    pub fn derive_csrf(&self, session_id: Uuid, cookie_hash: &[u8]) -> String {
        let mut mac =
            HmacSha256::new_from_slice(&self.csrf_salt).expect("HMAC accepts any 32-byte key");
        mac.update(b"loom-csrf-v1:");
        mac.update(session_id.as_bytes());
        mac.update(cookie_hash);
        URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
    }
}

/// Coarse client identifier for endpoint rate limits behind the trusted reverse proxy.
/// Uses the rightmost non-empty `X-Forwarded-For` entry (appended by the edge proxy) so
/// client-supplied leftmost values cannot spoof the rate-limit bucket.
pub fn client_rate_key(headers: &HeaderMap) -> String {
    headers
        .get_all("x-forwarded-for")
        .iter()
        .rev()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|raw| raw.split(',').rev())
        .map(str::trim)
        .find(|value| !value.is_empty())
        .or_else(|| {
            headers
                .get("x-real-ip")
                .and_then(|value| value.to_str().ok())
                .map(str::trim)
                .filter(|value| !value.is_empty())
        })
        .unwrap_or("unknown")
        .chars()
        .take(64)
        .collect()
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
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response.headers_mut().insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("strict-origin-when-cross-origin"),
    );
    response
        .headers_mut()
        .insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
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

/// Compare the `X-CSRF-Token` request header with the expected token in constant time.
pub fn require_csrf_header(headers: &HeaderMap, expected: &str) -> Result<(), ApiError> {
    let Some(provided) = headers.get("X-CSRF-Token").and_then(|v| v.to_str().ok()) else {
        return Err(ApiError::forbidden("Missing X-CSRF-Token header"));
    };
    if !constant_time_eq(provided.as_bytes(), expected.as_bytes()) {
        return Err(ApiError::forbidden("Invalid X-CSRF-Token"));
    }
    Ok(())
}

/// Authenticate a mutating WEB request: Origin + session cookie + constant-time `X-CSRF-Token`.
pub async fn authenticate_web_mutation(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<AuthenticatedWebSession, ApiError> {
    verify_origin(headers, &state.config.allowed_origin)?;
    let session = authenticate_web_session(state, headers).await?;
    require_csrf_header(headers, &session.csrf_token)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_limiter_enforces_window_and_bounds_buckets() {
        let mut limiter = SlidingWindowLimiter::new();
        let now = Instant::now();
        let window = StdDuration::from_secs(60);

        assert!(limiter.check("session-a", 2, window, now));
        assert!(limiter.check("session-a", 2, window, now));
        assert!(!limiter.check("session-a", 2, window, now));
        assert!(limiter.check("session-a", 2, window, now + window));

        for index in 0..=RATE_LIMIT_MAX_BUCKETS {
            assert!(limiter.check(&format!("session-{index}"), 2, window, now));
        }
        assert!(limiter.bucket_count() <= RATE_LIMIT_MAX_BUCKETS);
    }

    #[test]
    fn rate_limiter_prunes_expired_buckets() {
        let mut limiter = SlidingWindowLimiter::new();
        let now = Instant::now();
        let window = StdDuration::from_secs(60);
        assert!(limiter.check("old", 1, window, now));
        limiter.prune(now + window, window);
        assert_eq!(limiter.bucket_count(), 0);
    }

    #[test]
    fn receipt_dedupe_expires_and_stays_bounded() {
        let mut dedupe = TtlDedupeSet::new(StdDuration::from_secs(60), 2);
        let t0 = Instant::now();
        let t1 = t0 + StdDuration::from_secs(1);
        let t2 = t0 + StdDuration::from_secs(2);

        assert!(dedupe.claim("req-a", t0));
        assert!(!dedupe.claim("req-a", t1));
        assert!(dedupe.claim("req-b", t1));
        assert!(dedupe.claim("req-c", t2));
        assert_eq!(dedupe.len(), 2);
        assert!(!dedupe.claim("req-c", t2));

        let expired = t2 + StdDuration::from_secs(61);
        assert!(dedupe.claim("req-d", expired));
        assert_eq!(dedupe.len(), 1);
        assert!(!dedupe.claim("req-d", expired));
    }

    #[test]
    fn sse_slots_enforce_per_session_and_global_limits_and_release() {
        let mut slots = SseSlots::default();
        let session_a = Uuid::new_v4();
        let session_b = Uuid::new_v4();
        for _ in 0..MAX_SSE_PER_SESSION {
            assert!(slots.try_acquire(session_a));
        }
        assert!(!slots.try_acquire(session_a));
        assert!(slots.try_acquire(session_b));
        slots.release(session_a);
        assert!(slots.try_acquire(session_a));
        while slots.total < MAX_SSE_TOTAL {
            assert!(slots.try_acquire(Uuid::new_v4()));
        }
        assert!(!slots.try_acquire(Uuid::new_v4()));
        slots.release(session_a);
        assert!(slots.try_acquire(Uuid::new_v4()));
    }

    #[test]
    fn client_rate_key_uses_rightmost_forwarded_ip_and_ignores_spoofed_prefix() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("203.0.113.9, 198.51.100.7"),
        );
        assert_eq!(client_rate_key(&headers), "198.51.100.7");

        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("1.2.3.4, 198.51.100.8,  "),
        );
        assert_eq!(client_rate_key(&headers), "198.51.100.8");

        let mut multi = HeaderMap::new();
        multi.append("x-forwarded-for", HeaderValue::from_static("203.0.113.1"));
        multi.append(
            "x-forwarded-for",
            HeaderValue::from_static("198.51.100.1, 192.0.2.55"),
        );
        assert_eq!(client_rate_key(&multi), "192.0.2.55");

        let mut real_ip = HeaderMap::new();
        real_ip.insert("x-real-ip", HeaderValue::from_static("192.0.2.10"));
        assert_eq!(client_rate_key(&real_ip), "192.0.2.10");

        assert_eq!(client_rate_key(&HeaderMap::new()), "unknown");
    }

    #[test]
    fn json_response_includes_security_headers() {
        let resp = json_response(StatusCode::OK, &json!({"ok": true}), None);
        assert_eq!(
            resp.headers().get(header::X_CONTENT_TYPE_OPTIONS),
            Some(&HeaderValue::from_static("nosniff"))
        );
        assert_eq!(
            resp.headers().get(header::REFERRER_POLICY),
            Some(&HeaderValue::from_static("strict-origin-when-cross-origin"))
        );
        assert_eq!(
            resp.headers().get(header::X_FRAME_OPTIONS),
            Some(&HeaderValue::from_static("DENY"))
        );
    }
}
