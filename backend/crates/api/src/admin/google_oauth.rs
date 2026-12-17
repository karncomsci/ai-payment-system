//! Google OAuth login for Admin accounts.
//!
//! The flow uses the server-side authorization code exchange. Only an existing,
//! enabled Admin account mapped by a verified Google email can receive an Admin
//! session. Google client secrets stay in server environment variables.

use std::{
    env,
    io::Write,
    process::{Command, Stdio},
};

use axum::{
    Router,
    extract::State,
    response::{IntoResponse, Response},
    routing::get,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use http::{HeaderMap, HeaderValue, StatusCode, header};
use rand::RngCore;
use serde::Deserialize;
use serde_json::json;
use url::Url;

use crate::{
    GoogleOAuthConfig,
    session::{AppState, constant_time_eq, extract_cookie, generate_cookie_token, json_response},
};

use super::{Admin, SESSION_SECONDS, format_cookie, record_audit, valid_handle};

const STATE_COOKIE: &str = "admin_oauth_state";
const STATE_COOKIE_PATH: &str = "/api/v1/admin/oauth/google";
const STATE_TTL_SECONDS: i32 = 10 * 60;
const GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const GOOGLE_USERINFO_URL: &str = "https://openidconnect.googleapis.com/v1/userinfo";

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/admin/oauth/google", get(availability))
        .route("/api/v1/admin/oauth/google/start", get(start))
        .route("/api/v1/admin/oauth/google/callback", get(callback))
}

/// Read Google OAuth settings from server environment variables.
///
/// Returns `Ok(None)` when Google login is not configured. A partial or invalid
/// configuration is an error so a typo cannot silently disable the feature.
pub fn config_from_env(allowed_origin: &str) -> Result<Option<GoogleOAuthConfig>, String> {
    let client_id = env::var("GOOGLE_OAUTH_CLIENT_ID")
        .unwrap_or_default()
        .trim()
        .to_owned();
    let client_secret = env::var("GOOGLE_OAUTH_CLIENT_SECRET")
        .unwrap_or_default()
        .trim()
        .to_owned();
    let admin_emails_raw = env::var("GOOGLE_ADMIN_EMAILS")
        .unwrap_or_default()
        .trim()
        .to_owned();

    if client_id.is_empty() && client_secret.is_empty() && admin_emails_raw.is_empty() {
        return Ok(None);
    }
    if client_id.is_empty() || client_secret.is_empty() || admin_emails_raw.is_empty() {
        return Err(
            "GOOGLE_OAUTH_CLIENT_ID, GOOGLE_OAUTH_CLIENT_SECRET and GOOGLE_ADMIN_EMAILS must all be set to enable Google login"
                .into(),
        );
    }
    if client_id.len() > 512 || client_secret.len() > 512 {
        return Err("Google OAuth credentials are too long".into());
    }

    let redirect_uri = env::var("GOOGLE_OAUTH_REDIRECT_URI")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| {
            format!(
                "{}/api/v1/admin/oauth/google/callback",
                allowed_origin.trim_end_matches('/')
            )
        });
    let parsed_redirect = Url::parse(&redirect_uri)
        .map_err(|_| "GOOGLE_OAUTH_REDIRECT_URI must be a valid absolute URL")?;
    if !matches!(parsed_redirect.scheme(), "https" | "http")
        || parsed_redirect.host_str().is_none()
        || parsed_redirect.fragment().is_some()
    {
        return Err("GOOGLE_OAUTH_REDIRECT_URI must be a valid http(s) callback URL".into());
    }

    let admin_emails = parse_admin_emails(&admin_emails_raw)?;
    Ok(Some(GoogleOAuthConfig {
        client_id,
        client_secret,
        redirect_uri,
        admin_emails,
    }))
}

fn parse_admin_emails(raw: &str) -> Result<Vec<(String, String)>, String> {
    let mut mappings: Vec<(String, String)> = Vec::new();
    for entry in raw.split(',') {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        let Some((email, handle)) = entry.split_once(':') else {
            return Err(
                "GOOGLE_ADMIN_EMAILS entries must use email:handle, for example owner@gmail.com:admin07"
                    .into(),
            );
        };
        let email = normalize_email(email);
        let handle = handle.trim();
        if !valid_google_email(&email) {
            return Err("GOOGLE_ADMIN_EMAILS contains an invalid email address".into());
        }
        if !valid_handle(handle) || handle != handle.trim() {
            return Err("GOOGLE_ADMIN_EMAILS contains an invalid admin handle".into());
        }
        if mappings.iter().any(|(existing, _)| existing == &email) {
            return Err("GOOGLE_ADMIN_EMAILS contains the same email more than once".into());
        }
        mappings.push((email, handle.to_owned()));
    }
    if mappings.is_empty() {
        return Err("GOOGLE_ADMIN_EMAILS has no email:handle entries".into());
    }
    Ok(mappings)
}

fn normalize_email(email: &str) -> String {
    email.trim().to_ascii_lowercase()
}

fn valid_google_email(email: &str) -> bool {
    let Some((local, domain)) = email.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && !domain.is_empty()
        && domain.contains('.')
        && email.len() <= 254
        && !email.chars().any(char::is_whitespace)
}

async fn availability(State(state): State<AppState>) -> Response {
    json_response(
        StatusCode::OK,
        &json!({ "enabled": state.config.google_oauth.is_some() }),
        None,
    )
}

async fn start(State(state): State<AppState>) -> Response {
    let Some(config) = state.config.google_oauth.as_ref() else {
        return redirect(
            StatusCode::FOUND,
            &admin_redirect(&state, "google_unavailable"),
            &[],
        );
    };

    let mut raw = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut raw);
    let oauth_state = URL_SAFE_NO_PAD.encode(raw);

    let Ok(mut url) = Url::parse("https://accounts.google.com/o/oauth2/v2/auth") else {
        return redirect(
            StatusCode::FOUND,
            &admin_redirect(&state, "google_unavailable"),
            &[],
        );
    };
    url.query_pairs_mut()
        .append_pair("client_id", &config.client_id)
        .append_pair("redirect_uri", &config.redirect_uri)
        .append_pair("response_type", "code")
        .append_pair("scope", "openid email profile")
        .append_pair("state", &oauth_state)
        .append_pair("prompt", "select_account");

    let cookie = format!(
        "{STATE_COOKIE}={oauth_state}; HttpOnly; SameSite=Lax; Path={STATE_COOKIE_PATH}; Max-Age={STATE_TTL_SECONDS}{}",
        secure_suffix(&state)
    );
    redirect(StatusCode::FOUND, url.as_str(), &[cookie])
}

#[derive(Default, Deserialize)]
struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

fn parse_callback_query(raw: Option<&str>) -> CallbackQuery {
    let mut query = CallbackQuery::default();
    for (key, value) in url::form_urlencoded::parse(raw.unwrap_or("").as_bytes()) {
        match key.as_ref() {
            "code" => query.code = Some(value.into_owned()),
            "state" => query.state = Some(value.into_owned()),
            "error" if !value.is_empty() => query.error = Some(value.into_owned()),
            _ => {}
        }
    }
    query
}

async fn callback(State(state): State<AppState>, headers: HeaderMap, uri: http::Uri) -> Response {
    let query = parse_callback_query(uri.query());
    let clear_cookie = clear_state_cookie(&state);
    if query.error.is_some() {
        return redirect(
            StatusCode::SEE_OTHER,
            &admin_redirect(&state, "google_denied"),
            &[clear_cookie],
        );
    }

    let expected_state = extract_cookie(&headers, STATE_COOKIE);
    let supplied_state = query.state.as_deref().unwrap_or("");
    let state_ok = expected_state.as_deref().is_some_and(|expected| {
        expected.len() == 43
            && supplied_state.len() == 43
            && constant_time_eq(expected.as_bytes(), supplied_state.as_bytes())
    });
    if !state_ok {
        return redirect(
            StatusCode::SEE_OTHER,
            &admin_redirect(&state, "google_state"),
            &[clear_cookie],
        );
    }

    let Some(config) = state.config.google_oauth.as_ref() else {
        return redirect(
            StatusCode::SEE_OTHER,
            &admin_redirect(&state, "google_unavailable"),
            &[clear_cookie],
        );
    };
    let Some(code) = query
        .code
        .as_deref()
        .map(str::trim)
        .filter(|code| !code.is_empty() && code.len() <= 512)
    else {
        return redirect(
            StatusCode::SEE_OTHER,
            &admin_redirect(&state, "google_failed"),
            &[clear_cookie],
        );
    };
    if state.check_rate_limit("admin-google-login").is_err() {
        return redirect(
            StatusCode::SEE_OTHER,
            &admin_redirect(&state, "google_rate_limited"),
            &[clear_cookie],
        );
    }

    let email = match fetch_google_email(config.clone(), code.to_owned()).await {
        Ok(email) => email,
        Err(()) => {
            return redirect(
                StatusCode::SEE_OTHER,
                &admin_redirect(&state, "google_failed"),
                &[clear_cookie],
            );
        }
    };
    let Some(handle) = config
        .admin_emails
        .iter()
        .find(|(allowed, _)| allowed == &email)
        .map(|(_, handle)| handle.as_str())
    else {
        return redirect(
            StatusCode::SEE_OTHER,
            &admin_redirect(&state, "google_not_allowed"),
            &[clear_cookie],
        );
    };

    match issue_google_session(&state, handle).await {
        Ok((admin, cookie)) => {
            let _ = admin;
            redirect(
                StatusCode::SEE_OTHER,
                &admin_redirect(&state, ""),
                &[clear_cookie, cookie],
            )
        }
        Err(()) => redirect(
            StatusCode::SEE_OTHER,
            &admin_redirect(&state, "google_not_allowed"),
            &[clear_cookie],
        ),
    }
}

async fn issue_google_session(state: &AppState, handle: &str) -> Result<(Admin, String), ()> {
    let (token, token_hash) = generate_cookie_token();
    let mut tx = state.pool.begin().await.map_err(|_| ())?;
    let admin: Admin = sqlx::query_as(
        "WITH account AS (
             SELECT id, handle, role FROM admin_users
             WHERE handle = $1 AND enabled
             FOR SHARE
         ), issued AS (
             INSERT INTO admin_sessions (admin_id, token_hash, expires_at)
             SELECT id, $2, statement_timestamp() + make_interval(secs => $3) FROM account
             RETURNING id, token_hash
         )
         SELECT account.id, account.handle, account.role, issued.id AS session_id, issued.token_hash
         FROM account CROSS JOIN issued",
    )
    .bind(handle)
    .bind(token_hash.as_slice())
    .bind(f64::from(SESSION_SECONDS))
    .fetch_optional(&mut *tx)
    .await
    .map_err(|_| ())?
    .ok_or(())?;
    record_audit(&mut tx, &admin, "admin.login_google", admin.session_id)
        .await
        .map_err(|_| ())?;
    tx.commit().await.map_err(|_| ())?;
    let cookie = format_cookie(&token, SESSION_SECONDS, state.config.secure_cookies);
    Ok((admin, cookie))
}

fn admin_redirect(state: &AppState, error: &str) -> String {
    let base = state.config.allowed_origin.trim_end_matches('/');
    if error.is_empty() {
        format!("{base}/admin")
    } else {
        format!("{base}/admin?login_error={error}")
    }
}

fn secure_suffix(state: &AppState) -> &'static str {
    if state.config.secure_cookies {
        "; Secure"
    } else {
        ""
    }
}

fn clear_state_cookie(state: &AppState) -> String {
    format!(
        "{STATE_COOKIE}=; HttpOnly; SameSite=Lax; Path={STATE_COOKIE_PATH}; Max-Age=0{}",
        secure_suffix(state)
    )
}

fn redirect(status: StatusCode, location: &str, cookies: &[String]) -> Response {
    let mut response = status.into_response();
    let headers = response.headers_mut();
    if let Ok(location) = HeaderValue::from_str(location) {
        headers.insert(header::LOCATION, location);
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    for cookie in cookies {
        if let Ok(value) = HeaderValue::from_str(cookie) {
            headers.append(header::SET_COOKIE, value);
        }
    }
    response
}

#[derive(Clone)]
struct GoogleOAuthConfigForRequest {
    client_id: String,
    client_secret: String,
    redirect_uri: String,
}

impl From<GoogleOAuthConfig> for GoogleOAuthConfigForRequest {
    fn from(config: GoogleOAuthConfig) -> Self {
        Self {
            client_id: config.client_id,
            client_secret: config.client_secret,
            redirect_uri: config.redirect_uri,
        }
    }
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
}

#[derive(Deserialize)]
struct UserInfo {
    sub: String,
    email: Option<String>,
    email_verified: Option<bool>,
}

async fn fetch_google_email(config: GoogleOAuthConfig, code: String) -> Result<String, ()> {
    let config = GoogleOAuthConfigForRequest::from(config);
    tokio::task::spawn_blocking(move || {
        let form = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("code", &code)
            .append_pair("client_id", &config.client_id)
            .append_pair("client_secret", &config.client_secret)
            .append_pair("redirect_uri", &config.redirect_uri)
            .append_pair("grant_type", "authorization_code")
            .finish();
        let token_config = format!(
            "url = \"{GOOGLE_TOKEN_URL}\"\nrequest = \"POST\"\n\
             header = \"Content-Type: application/x-www-form-urlencoded\"\n\
             header = \"Accept: application/json\"\n\
             data-raw = \"{}\"\n",
            escape_curl_cfg(&form)
        );
        let token_json = curl_json(&token_config)?;
        let token: TokenResponse = serde_json::from_slice(&token_json).map_err(|_| ())?;
        if token.access_token.is_empty()
            || token.access_token.len() > 4096
            || token
                .access_token
                .bytes()
                .any(|byte| byte.is_ascii_control() || matches!(byte, b'"' | b'\\'))
        {
            return Err(());
        }
        let userinfo_config = format!(
            "url = \"{GOOGLE_USERINFO_URL}\"\nheader = \"Authorization: Bearer {}\"\n\
             header = \"Accept: application/json\"\n",
            token.access_token
        );
        let userinfo_json = curl_json(&userinfo_config)?;
        let userinfo: UserInfo = serde_json::from_slice(&userinfo_json).map_err(|_| ())?;
        if userinfo.sub.trim().is_empty() || userinfo.email_verified != Some(true) {
            return Err(());
        }
        let email = normalize_email(userinfo.email.as_deref().unwrap_or(""));
        valid_google_email(&email).then_some(email).ok_or(())
    })
    .await
    .map_err(|_| ())?
}

fn curl_json(config: &str) -> Result<Vec<u8>, ()> {
    let mut child = Command::new("curl")
        .args([
            "--disable",
            "--config",
            "-",
            "--proto",
            "=https",
            "--silent",
            "--fail",
            "--max-time",
            "15",
            "--max-filesize",
            "262144",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| ())?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(config.as_bytes()).map_err(|_| ())?;
    }
    let output = child.wait_with_output().map_err(|_| ())?;
    if !output.status.success() {
        return Err(());
    }
    Ok(output.stdout)
}

fn escape_curl_cfg(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_email_to_handle_mappings() {
        let mappings =
            parse_admin_emails("Owner@Gmail.com:admin07, staff@example.com : ops-1").unwrap();
        assert_eq!(
            mappings,
            vec![
                ("owner@gmail.com".to_owned(), "admin07".to_owned()),
                ("staff@example.com".to_owned(), "ops-1".to_owned()),
            ]
        );
    }

    #[test]
    fn rejects_bad_mappings() {
        assert!(parse_admin_emails("owner@gmail.com").is_err());
        assert!(parse_admin_emails("owner@gmail.com:ADMIN").is_err());
        assert!(parse_admin_emails("not-an-email:admin07").is_err());
        assert!(parse_admin_emails("owner@gmail.com:admin07,owner@gmail.com:admin08").is_err());
    }

    #[test]
    fn validates_google_emails() {
        assert!(valid_google_email("owner@gmail.com"));
        assert!(!valid_google_email("owner@gmail"));
        assert!(!valid_google_email("owner @gmail.com"));
        assert!(!valid_google_email("@gmail.com"));
    }

    #[test]
    fn parses_oauth_callback_query() {
        let query = parse_callback_query(Some("code=abc%2F123&state=xyz&error="));
        assert_eq!(query.code.as_deref(), Some("abc/123"));
        assert_eq!(query.state.as_deref(), Some("xyz"));
        assert_eq!(query.error, None);

        let denied = parse_callback_query(Some("error=access_denied&state=xyz"));
        assert_eq!(denied.error.as_deref(), Some("access_denied"));
        assert_eq!(denied.code, None);
        assert_eq!(parse_callback_query(None).state, None);
    }
}
