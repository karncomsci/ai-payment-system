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
            codex: "default".into(),
            google_antigravity: "gemini-2.5-pro".into(),
        }
    }
}

impl ProviderModels {
    fn is_allowed(&self) -> bool {
        matches!(self.claude_code.as_str(), "sonnet" | "opus" | "haiku")
            && matches!(self.codex.as_str(), "default" | "gpt-6.3-astra")
            && matches!(
                self.google_antigravity.as_str(),
                "gemini-2.5-pro" | "gemini-2.5-flash" | "gemini-2.0-flash"
            )
    }

    /// Brings previously stored unsupported Codex choices back to the account default.
    fn normalized(mut self) -> Self {
        if !matches!(self.codex.as_str(), "default" | "gpt-6.3-astra") {
            self.codex = "default".into();
        }
        self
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) codex_available: Option<bool>,
}

impl From<SettingsRow> for Settings {
    fn from(row: SettingsRow) -> Self {
        Self {
            version: row.version,
            provider_order: row.provider_order,
            automatic_fallback: row.automatic_fallback,
            provider_models: row.provider_models.0.normalized(),
            codex_available: None,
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

    pub(crate) fn model_for(&self, id: AgentId) -> Option<&str> {
        match id {
            AgentId::Claude => Some(&self.provider_models.claude_code),
            AgentId::Codex => Some(&self.provider_models.codex),
            AgentId::Gemini => Some(&self.provider_models.google_antigravity),
        }
        .map(String::as_str)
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
    let mut settings = load(&mut tx).await?.unwrap_or_else(|| Settings {
        version: 0,
        provider_order: [
            Provider::Codex,
            Provider::ClaudeCode,
            Provider::GoogleAntigravity,
        ]
        .map(|provider| provider.as_str().to_owned())
        .to_vec(),
        automatic_fallback: state.config.mock_quota_exhausted,
        provider_models: ProviderModels::default(),
        codex_available: None,
    });
    if state.config.codex_agent_enabled {
        settings.provider_order.sort_by_key(|id| id != "codex");
        settings.codex_available = Some(true);
    }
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
    if state.config.codex_agent_enabled && first != Provider::Codex {
        return Err(ApiError::bad_request(
            "The primary assistant must be verified for automated replies",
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
            codex_available: state.config.codex_agent_enabled.then_some(true),
        }),
        None,
    ))
}
