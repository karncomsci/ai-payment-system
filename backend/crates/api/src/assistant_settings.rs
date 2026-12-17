//! The configurable roster is limited to local mock agents. Provider login and
//! subscription entitlements must be verified before offering any real account.

use ai_orchestrator::chat::AgentId;
use axum::{Router, extract::State, response::Response, routing::get};
use bytes::Bytes;
use http::{HeaderMap, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgConnection, types::Json};

use crate::{
    admin::{authenticate, authenticate_mutation, record_audit},
    session::{ApiError, AppState, json_response},
    web::parse_json,
};

pub(crate) fn routes() -> Router<AppState> {
    Router::new().route(
        "/api/v1/admin/assistant",
        get(get_settings).put(save_settings),
    )
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Provider {
    ClaudeCode,
    Codex,
    GoogleAntigravity,
}

impl Provider {
    const fn as_str(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude_code",
            Self::Codex => "codex",
            Self::GoogleAntigravity => "google_antigravity",
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ProviderModels {
    claude_code: String,
    codex: String,
    google_antigravity: String,
}

impl Default for ProviderModels {
    fn default() -> Self {
        Self {
            claude_code: "sonnet".into(),
            codex: "gpt-5-codex".into(),
            google_antigravity: "gemini-2.5-pro".into(),
        }
    }
}

impl ProviderModels {
    fn is_allowed(&self) -> bool {
        matches!(self.claude_code.as_str(), "sonnet" | "opus" | "haiku")
            && matches!(
                self.codex.as_str(),
                "gpt-5-codex" | "gpt-5" | "codex-mini-latest"
            )
            && matches!(
                self.google_antigravity.as_str(),
                "gemini-2.5-pro" | "gemini-2.5-flash" | "gemini-2.0-flash"
            )
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    version: i64,
    provider_order: [Provider; 3],
    automatic_fallback: bool,
    provider_models: ProviderModels,
}

#[derive(FromRow)]
struct SettingsRow {
    version: i64,
    provider_order: Vec<String>,
    automatic_fallback: bool,
    provider_models: Json<ProviderModels>,
}

#[derive(Serialize)]
pub(crate) struct Settings {
    version: i64,
    provider_order: Vec<String>,
    pub(crate) automatic_fallback: bool,
    provider_models: ProviderModels,
}

impl From<SettingsRow> for Settings {
    fn from(row: SettingsRow) -> Self {
        Self {
            version: row.version,
            provider_order: row.provider_order,
            automatic_fallback: row.automatic_fallback,
            provider_models: row.provider_models.0,
        }
    }
}

impl Settings {
    pub(crate) fn agents(&self) -> impl Iterator<Item = AgentId> + '_ {
        self.provider_order
            .iter()
            .filter_map(|provider| match provider.as_str() {
                "claude_code" => Some(AgentId::Claude),
                "codex" => Some(AgentId::Codex),
                "google_antigravity" => Some(AgentId::Gemini),
                _ => None,
            })
    }
}

pub(crate) async fn load(connection: &mut PgConnection) -> Result<Option<Settings>, ApiError> {
    sqlx::query_as::<_, SettingsRow>(
        "SELECT version, provider_order, automatic_fallback, provider_models
         FROM mock_assistant_settings",
    )
    .fetch_optional(connection)
    .await
    .map(|row| row.map(Settings::from))
    .map_err(|_| ApiError::internal())
}

async fn get_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let mut tx = state.pool.begin().await.map_err(|_| ApiError::internal())?;
    authenticate(&state, &headers, &mut tx)
        .await?
        .require_role("OWNER")?;
    let settings = load(&mut tx).await?.unwrap_or_else(|| Settings {
        version: 0,
        provider_order: [
            Provider::ClaudeCode,
            Provider::Codex,
            Provider::GoogleAntigravity,
        ]
        .map(|provider| provider.as_str().to_owned())
        .to_vec(),
        automatic_fallback: state.config.mock_quota_exhausted,
        provider_models: ProviderModels::default(),
    });
    tx.commit().await.map_err(|_| ApiError::internal())?;
    Ok(json_response(StatusCode::OK, &json!(settings), None))
}

async fn save_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let mut tx = state.pool.begin().await.map_err(|_| ApiError::internal())?;
    let admin = authenticate_mutation(&state, &headers, &mut tx).await?;
    admin.require_role("OWNER")?;
    let update: Update = parse_json(&body)?;
    let [first, second, third] = update.provider_order;
    if first == second || first == third || second == third || update.version < 0 {
        return Err(ApiError::bad_request(
            "Each mock provider must appear exactly once",
        ));
    }
    if !update.provider_models.is_allowed() {
        return Err(ApiError::bad_request(
            "Unsupported model selected for assistant provider",
        ));
    }
    let names: Vec<_> = update
        .provider_order
        .map(|provider| provider.as_str().to_owned())
        .to_vec();
    let models = Json(&update.provider_models);
    let version: Option<i64> = if update.version == 0 {
        sqlx::query_scalar(
            "INSERT INTO mock_assistant_settings
                 (version, provider_order, automatic_fallback, provider_models)
             VALUES (1, $1, $2, $3) ON CONFLICT DO NOTHING RETURNING version",
        )
        .bind(&names)
        .bind(update.automatic_fallback)
        .bind(models)
        .fetch_optional(&mut *tx)
        .await
    } else {
        sqlx::query_scalar(
            "UPDATE mock_assistant_settings
             SET version = version + 1, provider_order = $1, automatic_fallback = $2,
                 provider_models = $3
             WHERE version = $4 RETURNING version",
        )
        .bind(&names)
        .bind(update.automatic_fallback)
        .bind(models)
        .bind(update.version)
        .fetch_optional(&mut *tx)
        .await
    }
    .map_err(|_| ApiError::internal())?;
    let version = version.ok_or_else(|| {
        ApiError::new(
            StatusCode::CONFLICT,
            "STALE_ADMIN_EDIT",
            "Reload assistant settings",
            false,
        )
    })?;
    record_audit(&mut tx, &admin, "assistant.configure_mock", version).await?;
    tx.commit().await.map_err(|_| ApiError::internal())?;
    Ok(json_response(
        StatusCode::OK,
        &json!(Settings {
            version,
            provider_order: names,
            automatic_fallback: update.automatic_fallback,
            provider_models: update.provider_models,
        }),
        None,
    ))
}
