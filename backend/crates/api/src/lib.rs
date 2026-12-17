//! HTTP API and SSE surface for Website and LINE ingress.

pub mod admin;
mod assistant_settings;
pub mod events;
mod handoff;
pub mod health;
pub mod line_checkout;
pub mod line_form;
pub mod line_webhook;
pub mod method_change;
pub mod receipt;
pub mod session;
mod stripe_checkout;
mod stripe_order;
pub mod web;

use axum::Router;
use infrastructure::mailer::MockReceiptMailer;
use sqlx::PgPool;

use crate::session::AppState;

/// LINE OA & LIFF server-side configuration (mock/fixture defaults for local & CI).
#[derive(Clone, Debug)]
pub struct LineConfig {
    pub real_mode: bool,
    pub channel_secret: String,
    pub destination: String,
    pub login_channel_id: String,
    pub id_token_issuer: String,
    pub id_token_secret: String,
    pub liff_id: Option<String>,
}

impl LineConfig {
    pub fn mock_default() -> Self {
        Self {
            real_mode: false,
            channel_secret: "test-line-channel-secret-not-live".into(),
            destination: "U11111111111111111111111111111111".into(),
            login_channel_id: "2000000001".into(),
            id_token_issuer: "https://access.line.me".into(),
            id_token_secret: "test-line-id-token-secret-not-live".into(),
            liff_id: None,
        }
    }
}

/// Server-side origin and cookie policy for the HTTP API.
#[derive(Clone)]
pub struct ApiConfig {
    pub allowed_origin: String,
    pub checkout_origin: String,
    pub secure_cookies: bool,
    pub mock_quota_exhausted: bool,
    pub csrf_key: Option<[u8; 32]>,
    pub line_routes_enabled: bool,
    pub line: LineConfig,
    pub google_oauth: Option<GoogleOAuthConfig>,
}

/// Google OAuth settings for Admin login.
#[derive(Clone)]
pub struct GoogleOAuthConfig {
    pub client_id: String,
    pub client_secret: String,
    pub redirect_uri: String,
    pub admin_emails: Vec<(String, String)>,
}

impl ApiConfig {
    pub fn mock_default() -> Self {
        Self {
            allowed_origin: "http://127.0.0.1:3100".into(),
            checkout_origin: "https://mock-shop.example.invalid".into(),
            secure_cookies: false,
            mock_quota_exhausted: false,
            csrf_key: None,
            line_routes_enabled: true,
            line: LineConfig::mock_default(),
            google_oauth: None,
        }
    }
}

/// Construct the Axum application router with health, Website API, LINE ingress, and SSE routes.
pub fn app(pool: PgPool, config: ApiConfig) -> Router {
    app_with_state(AppState::new(pool, config))
}

/// Construct the Axum application router with a caller-supplied `MockReceiptMailer` (for tests).
pub fn app_with_mailer(pool: PgPool, config: ApiConfig, mailer: MockReceiptMailer) -> Router {
    app_with_state(AppState::with_mailer(pool, config, mailer))
}

fn app_with_state(state: AppState) -> Router {
    let routes = health::routes()
        .merge(admin::routes(state.clone()))
        .merge(handoff::customer_routes(state.clone()))
        .merge(web::routes(state.clone()))
        .merge(stripe_checkout::routes(state.clone()))
        .merge(stripe_order::routes(state.clone()))
        .merge(method_change::routes(state.clone()))
        .merge(receipt::routes(state.clone()));
    if state.config.line_routes_enabled {
        routes
            .merge(line_webhook::routes(state.clone()))
            .merge(line_form::routes(state.clone()))
            .merge(line_checkout::routes(state))
    } else {
        routes
    }
}
