//! HTTP API and SSE surface for Website storefront and admin.

pub mod admin;
mod assistant_settings;
pub mod events;
mod handoff;
pub mod health;
pub mod method_change;
pub mod receipt;
pub mod session;
mod stripe_checkout;
mod stripe_order;
pub mod web;

use std::{path::PathBuf, process::Stdio};

use axum::Router;
use infrastructure::mailer::MockReceiptMailer;
use sqlx::PgPool;

use crate::session::AppState;

/// Local Codex CLI path configured for subscription-backed storefront replies.
pub(crate) fn codex_bin_path() -> PathBuf {
    std::env::var("CODEX_BIN")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("codex"))
}

/// Confirms the CLI exists and is signed in before exposing Codex as available.
pub fn codex_cli_logged_in() -> bool {
    let bin = codex_bin_path();
    if !bin.is_absolute() {
        return false;
    }
    let mut command = std::process::Command::new(bin);
    command.env_clear();
    for key in [
        "PATH",
        "HOME",
        "USERPROFILE",
        "CODEX_HOME",
        "SystemRoot",
        "LOCALAPPDATA",
        "APPDATA",
        "TEMP",
        "TMP",
        "TMPDIR",
        "LANG",
    ] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    command
        .args(["login", "status"])
        .stdin(Stdio::null())
        .output()
        .is_ok_and(|output| {
            output.status.success()
                && [output.stdout, output.stderr].iter().any(|stream| {
                    String::from_utf8_lossy(stream)
                        .lines()
                        .any(|line| line.trim().eq_ignore_ascii_case("Logged in using ChatGPT"))
                })
        })
}

/// Server-side origin and cookie policy for the HTTP API.
#[derive(Clone)]
pub struct ApiConfig {
    pub allowed_origin: String,
    pub checkout_origin: String,
    pub secure_cookies: bool,
    pub mock_quota_exhausted: bool,
    pub codex_agent_enabled: bool,
    pub csrf_key: Option<[u8; 32]>,
}

impl ApiConfig {
    pub fn mock_default() -> Self {
        Self {
            allowed_origin: "http://127.0.0.1:3100".into(),
            checkout_origin: "https://mock-shop.example.invalid".into(),
            secure_cookies: false,
            mock_quota_exhausted: false,
            codex_agent_enabled: false,
            csrf_key: None,
        }
    }
}

/// Construct the Axum application router with health, Website API, Admin, and SSE routes.
pub fn app(pool: PgPool, config: ApiConfig) -> Router {
    app_with_state(AppState::new(pool, config))
}

/// Construct the Axum application router with a caller-supplied `MockReceiptMailer` (for tests).
pub fn app_with_mailer(pool: PgPool, config: ApiConfig, mailer: MockReceiptMailer) -> Router {
    app_with_state(AppState::with_mailer(pool, config, mailer))
}

fn app_with_state(state: AppState) -> Router {
    health::routes()
        .merge(admin::routes(state.clone()))
        .merge(handoff::customer_routes(state.clone()))
        .merge(web::routes(state.clone()))
        .merge(stripe_checkout::routes(state.clone()))
        .merge(stripe_order::routes(state.clone()))
        .merge(method_change::routes(state.clone()))
        .merge(receipt::routes(state))
}
