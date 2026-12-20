//! LINE LIFF ID token verification and one-time `form_grants` session exchange (T042, FR-003, FR-004, L2).

use axum::{
    Router,
    extract::State,
    response::Response,
    routing::{get, post},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use bytes::Bytes;
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use http::{HeaderMap, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::Sha256;
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use crate::{
    LineConfig,
    session::{
        ApiError, AppState, client_rate_key, constant_time_eq, extract_session_cookie,
        format_session_cookie, json_response, sha256_bytes, verify_origin,
    },
};

type HmacSha256 = Hmac<Sha256>;

const FORM_COOKIE_PREFIX: &str = "lf1.";
const FORM_SESSION_CLIENT_LIMIT: usize = 30;
const FORM_SESSION_GLOBAL_LIMIT: usize = 600;

pub fn routes(state: AppState) -> Router {
    Router::new()
        .route("/api/v1/line/form-session", post(exchange_form_session))
        .route("/api/v1/line/public-config", get(read_public_line_config))
        .with_state(state)
}

async fn read_public_line_config(State(state): State<AppState>) -> Response {
    json_response(
        StatusCode::OK,
        &json!({
            "real_mode": state.config.line.real_mode,
            "liff_id": state.config.line.liff_id,
        }),
        None,
    )
}

/// Verified LINE Login ID token claims.
#[derive(Clone, Debug)]
pub struct VerifiedLineIdToken {
    pub sub: String,
    pub iss: String,
    pub aud: String,
    pub exp: i64,
}

#[derive(Deserialize)]
struct JwtHeader {
    alg: String,
}

#[derive(Deserialize, Serialize)]
struct JwtClaims {
    iss: String,
    aud: String,
    sub: String,
    exp: i64,
}

/// Sign a test/fixture HS256 LINE ID token (for local/CI tests without live LINE Login).
pub fn sign_test_line_id_token(secret: &str, iss: &str, aud: &str, sub: &str, exp: i64) -> String {
    let header_b64 = URL_SAFE_NO_PAD.encode(br#"{"alg":"HS256","typ":"JWT"}"#);
    let claims = JwtClaims {
        iss: iss.to_owned(),
        aud: aud.to_owned(),
        sub: sub.to_owned(),
        exp,
    };
    let payload_b64 = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims).expect("jwt claims json"));
    let signing_input = format!("{header_b64}.{payload_b64}");
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key size");
    mac.update(signing_input.as_bytes());
    let sig_b64 = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    format!("{signing_input}.{sig_b64}")
}

/// Verify a LINE ID token on the server: signature, `iss`, `aud`, `exp`, and non-empty `sub`.
/// - In `LINE_MODE=fixtures` (`!config.real_mode`): verifies local HS256 test tokens offline.
/// - In `LINE_MODE=real` (`config.real_mode`): verifies real LIFF RS256/ES256 ID tokens via
///   LINE's official `POST https://api.line.me/oauth2/v2.1/verify` endpoint.
pub async fn verify_line_id_token(
    token: &str,
    config: &LineConfig,
    now_unix: i64,
) -> Result<VerifiedLineIdToken, ApiError> {
    let claims = if config.real_mode {
        verify_real_line_id_token_via_api(token, &config.login_channel_id).await?
    } else {
        verify_fixture_hs256_id_token(token, config)?
    };

    if claims.iss != config.id_token_issuer {
        return Err(ApiError::unauthorized("LINE ID token issuer mismatch"));
    }
    if claims.aud != config.login_channel_id {
        return Err(ApiError::unauthorized("LINE ID token audience mismatch"));
    }
    if claims.exp <= now_unix {
        return Err(ApiError::unauthorized("LINE ID token expired"));
    }
    if claims.sub.trim().is_empty() {
        return Err(ApiError::unauthorized("LINE ID token missing subject"));
    }

    Ok(VerifiedLineIdToken {
        sub: claims.sub,
        iss: claims.iss,
        aud: claims.aud,
        exp: claims.exp,
    })
}

fn verify_fixture_hs256_id_token(token: &str, config: &LineConfig) -> Result<JwtClaims, ApiError> {
    let mut parts = token.split('.');
    let (Some(header_b64), Some(payload_b64), Some(sig_b64), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(ApiError::unauthorized("Malformed LINE ID token"));
    };

    let header_bytes = URL_SAFE_NO_PAD
        .decode(header_b64.as_bytes())
        .map_err(|_| ApiError::unauthorized("Invalid LINE ID token header"))?;
    let header: JwtHeader = serde_json::from_slice(&header_bytes)
        .map_err(|_| ApiError::unauthorized("Invalid LINE ID token header JSON"))?;
    if header.alg != "HS256" {
        return Err(ApiError::unauthorized(
            "Unsupported LINE ID token algorithm",
        ));
    }

    let provided_sig = URL_SAFE_NO_PAD
        .decode(sig_b64.as_bytes())
        .map_err(|_| ApiError::unauthorized("Invalid LINE ID token signature"))?;
    let signing_input = format!("{header_b64}.{payload_b64}");
    let mut mac = HmacSha256::new_from_slice(config.id_token_secret.as_bytes())
        .expect("HMAC accepts any key size");
    mac.update(signing_input.as_bytes());
    let expected_sig = mac.finalize().into_bytes();
    if !constant_time_eq(&provided_sig, expected_sig.as_slice()) {
        return Err(ApiError::unauthorized("Invalid LINE ID token signature"));
    }

    let payload_bytes = URL_SAFE_NO_PAD
        .decode(payload_b64.as_bytes())
        .map_err(|_| ApiError::unauthorized("Invalid LINE ID token payload"))?;
    serde_json::from_slice(&payload_bytes)
        .map_err(|_| ApiError::unauthorized("Invalid LINE ID token claims"))
}

async fn verify_real_line_id_token_via_api(
    token: &str,
    client_id: &str,
) -> Result<JwtClaims, ApiError> {
    let encoded = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("id_token", token)
        .append_pair("client_id", client_id)
        .finish();
    let cfg = format!(
        "url = \"https://api.line.me/oauth2/v2.1/verify\"\n\
         request = \"POST\"\n\
         header = \"Content-Type: application/x-www-form-urlencoded\"\n\
         header = \"Accept: application/json\"\n\
         data-raw = \"{}\"\n",
        infrastructure::curl::escape_config(&encoded)
    );

    let out = infrastructure::curl::request(cfg, 8)
        .await
        .map_err(|error| match error {
            infrastructure::curl::CurlError::Unavailable => ApiError::internal(),
            infrastructure::curl::CurlError::Failed => {
                ApiError::unauthorized("LINE ID token verification rejected")
            }
        })?;
    serde_json::from_slice(&out).map_err(|_| ApiError::unauthorized("Invalid LINE verify response"))
}

/// Issue a one-time `form_grants` token for a LINE cart (stores only SHA-256 hash in DB).
pub async fn issue_line_form_grant(
    pool: &PgPool,
    cart_id: Uuid,
    cart_version: i64,
    owner_id: Uuid,
    ttl_minutes: i32,
) -> Result<String, sqlx::Error> {
    let raw_grant = Uuid::new_v4().to_string();
    let token_hash = sha256_bytes(raw_grant.as_bytes());
    sqlx::query(
        "INSERT INTO form_grants
            (cart_id, cart_version, owner_id, channel, purpose, token_hash, expires_at)
         VALUES ($1, $2, $3, 'LINE', 'ADDRESS', $4,
                 statement_timestamp() + make_interval(mins => $5))",
    )
    .bind(cart_id)
    .bind(cart_version)
    .bind(owner_id)
    .bind(token_hash.as_slice())
    .bind(ttl_minutes)
    .execute(pool)
    .await?;
    Ok(raw_grant)
}

/// Restricted LINE form session claims carried inside the server-signed HttpOnly cookie.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct LineFormSession {
    pub grant_id: Uuid,
    pub owner_id: Uuid,
    pub cart_id: Uuid,
    pub cart_version: i64,
    pub exp: i64,
}

/// Derive a dedicated signing key for form-session cookies from the LINE channel secret.
/// The channel secret itself stays reserved for webhook signature verification.
fn form_cookie_key(state: &AppState) -> [u8; 32] {
    let mut mac = HmacSha256::new_from_slice(state.config.line.channel_secret.as_bytes())
        .expect("HMAC accepts any key size");
    mac.update(b"loom-line-form-cookie-key-v1");
    mac.finalize().into_bytes().into()
}

fn form_cookie_mac(key: &[u8; 32], payload_b64: &str) -> [u8; 32] {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC accepts any key size");
    mac.update(b"loom-line-form-v1:");
    mac.update(payload_b64.as_bytes());
    mac.finalize().into_bytes().into()
}

fn sign_form_cookie_value(state: &AppState, claims: &LineFormSession) -> String {
    let payload_b64 =
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(claims).expect("form session json"));
    let sig_b64 = URL_SAFE_NO_PAD.encode(form_cookie_mac(&form_cookie_key(state), &payload_b64));
    format!("{FORM_COOKIE_PREFIX}{payload_b64}.{sig_b64}")
}

/// Verify and decode a restricted LINE form session cookie, if present.
pub fn authenticate_line_form_session(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Option<(LineFormSession, String)>, ApiError> {
    let Some(raw) = extract_session_cookie(headers) else {
        return Ok(None);
    };
    let Some(rest) = raw.strip_prefix(FORM_COOKIE_PREFIX) else {
        return Ok(None);
    };
    let Some((payload_b64, sig_b64)) = rest.split_once('.') else {
        return Err(ApiError::unauthorized("Malformed LINE form session"));
    };
    let provided_sig = URL_SAFE_NO_PAD
        .decode(sig_b64.as_bytes())
        .map_err(|_| ApiError::unauthorized("Invalid LINE form session signature"))?;
    let expected_sig = form_cookie_mac(&form_cookie_key(state), payload_b64);
    if !constant_time_eq(&provided_sig, expected_sig.as_slice()) {
        return Err(ApiError::unauthorized(
            "Invalid LINE form session signature",
        ));
    }

    let payload_bytes = URL_SAFE_NO_PAD
        .decode(payload_b64.as_bytes())
        .map_err(|_| ApiError::unauthorized("Invalid LINE form session payload"))?;
    let claims: LineFormSession = serde_json::from_slice(&payload_bytes)
        .map_err(|_| ApiError::unauthorized("Invalid LINE form session claims"))?;
    if claims.exp <= Utc::now().timestamp() {
        return Err(ApiError::unauthorized("LINE form session expired"));
    }

    let cookie_hash = sha256_bytes(raw.as_bytes());
    let csrf_token = state.derive_csrf(claims.grant_id, &cookie_hash);
    Ok(Some((claims, csrf_token)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FormSessionRequest {
    grant: String,
    id_token: String,
}

#[derive(FromRow)]
struct GrantRow {
    id: Uuid,
    cart_id: Uuid,
    cart_version: i64,
    current_cart_version: i64,
    owner_id: Uuid,
    line_user_id: String,
    expires_at: DateTime<Utc>,
    used_at: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
}

async fn exchange_form_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    verify_origin(&headers, &state.config.allowed_origin)?;
    let client = client_rate_key(&headers);
    state.check_rate_limit_with(
        &format!("line-form-session:client:{client}"),
        FORM_SESSION_CLIENT_LIMIT,
    )?;
    state.check_rate_limit_with("line-form-session:global", FORM_SESSION_GLOBAL_LIMIT)?;
    let req: FormSessionRequest = serde_json::from_slice(&body)
        .map_err(|_| ApiError::bad_request("Invalid form session request"))?;
    let grant = req.grant.trim();
    let id_token = req.id_token.trim();
    if grant.is_empty() || id_token.is_empty() {
        return Err(ApiError::bad_request("grant and id_token are required"));
    }

    let verified =
        verify_line_id_token(id_token, &state.config.line, Utc::now().timestamp()).await?;
    let token_hash = sha256_bytes(grant.as_bytes());

    let mut tx = state.pool.begin().await.map_err(|_| ApiError::internal())?;
    let row: Option<GrantRow> = sqlx::query_as(
        "SELECT g.id,
                g.cart_id,
                g.cart_version,
                c.version AS current_cart_version,
                g.owner_id,
                s.line_user_id,
                g.expires_at,
                g.used_at,
                statement_timestamp() AS now
         FROM form_grants g
         JOIN carts c ON c.id = g.cart_id AND c.owner_id = g.owner_id AND c.channel = 'LINE'
         JOIN sessions s ON s.id = c.session_id AND s.channel = 'LINE'
         WHERE g.token_hash = $1
           AND g.purpose = 'ADDRESS'
           AND s.line_destination = $2
         FOR UPDATE OF g",
    )
    .bind(token_hash.as_slice())
    .bind(&state.config.line.destination)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|_| ApiError::internal())?;

    let Some(row) = row else {
        return Err(ApiError::forbidden("Form grant is invalid or unavailable"));
    };
    if row.line_user_id != verified.sub {
        return Err(ApiError::forbidden(
            "LINE user does not match the owner of this form grant",
        ));
    }
    if row.used_at.is_some() {
        return Err(ApiError::new(
            StatusCode::GONE,
            "GRANT_ALREADY_USED",
            "Form grant has already been redeemed",
            false,
        ));
    }
    if row.now >= row.expires_at {
        return Err(ApiError::new(
            StatusCode::GONE,
            "GRANT_EXPIRED",
            "Form grant has expired",
            false,
        ));
    }
    if row.current_cart_version != row.cart_version {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "STALE_CART",
            "Cart has changed since this form link was issued",
            true,
        ));
    }

    sqlx::query("UPDATE form_grants SET used_at = $1 WHERE id = $2")
        .bind(row.now)
        .bind(row.id)
        .execute(&mut *tx)
        .await
        .map_err(|_| ApiError::internal())?;
    tx.commit().await.map_err(|_| ApiError::internal())?;

    let form_claims = LineFormSession {
        grant_id: row.id,
        owner_id: row.owner_id,
        cart_id: row.cart_id,
        cart_version: row.cart_version,
        exp: row.expires_at.timestamp(),
    };
    let raw_cookie = sign_form_cookie_value(&state, &form_claims);
    let cookie_hash = sha256_bytes(raw_cookie.as_bytes());
    let csrf_token = state.derive_csrf(row.id, &cookie_hash);
    let set_cookie = format_session_cookie(&raw_cookie, state.config.secure_cookies);

    Ok(json_response(
        StatusCode::CREATED,
        &json!({
            "cart_id": row.cart_id.to_string(),
            "csrf_token": csrf_token,
        }),
        Some(&set_cookie),
    ))
}
