//! MCP host for locally spawned, service-scoped stdio connections.

use std::{path::Path, time::Duration};

use application::payment_creation::PaymentJobClaim;
use rmcp::{
    ServiceExt,
    model::{CallToolRequestParams, CallToolResult, JsonObject, Tool},
    service::{RoleClient, RunningService},
    transport::TokioChildProcess,
};
use tokio::process::Command;

const RPC_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, thiserror::Error)]
pub enum McpHostError {
    #[error("MCP server could not start or initialize")]
    Start,
    #[error("MCP request timed out")]
    Timeout,
    #[error("MCP server rejected the request")]
    Request(#[from] rmcp::ServiceError),
}

pub struct McpHost {
    client: RunningService<RoleClient, ()>,
    protocol_version: String,
}

impl McpHost {
    /// Only a catalog connection belongs in an Agent subprocess.
    pub async fn catalog(executable: &Path, catalog_url: &str) -> Result<Self, McpHostError> {
        let mut command = Self::command(executable)?;
        command.env("MCP_CATALOG_DATABASE_URL", catalog_url);
        Self::start(command).await
    }

    /// A trusted worker supplies a claim for one committed create job.
    pub async fn payment_worker(
        executable: &Path,
        database_url: &str,
        checkout_origin: &str,
        claim: PaymentJobClaim,
    ) -> Result<Self, McpHostError> {
        let mut command = Self::command(executable)?;
        command
            .arg("--payment-worker")
            .env("MCP_WORKER_DATABASE_URL", database_url)
            .env("MCP_MOCK_CHECKOUT_ORIGIN", checkout_origin)
            .env("MCP_PAYMENT_JOB_ID", claim.job_id.to_string())
            .env("MCP_PAYMENT_JOB_ATTEMPTS", claim.attempts.to_string());
        Self::start(command).await
    }

    fn command(executable: &Path) -> Result<Command, McpHostError> {
        if !executable.is_absolute() {
            return Err(McpHostError::Start);
        }
        let mut command = Command::new(executable);
        command.env_clear();
        // Preserve the Windows system directory without inheriting user or API credentials.
        if let Some(system_root) = std::env::var_os("SystemRoot") {
            command.env("SystemRoot", system_root);
        }
        Ok(command)
    }

    async fn start(command: Command) -> Result<Self, McpHostError> {
        let transport = TokioChildProcess::new(command).map_err(|_| McpHostError::Start)?;
        let client = tokio::time::timeout(RPC_TIMEOUT, ().serve(transport))
            .await
            .map_err(|_| McpHostError::Timeout)?
            .map_err(|_| McpHostError::Start)?;
        let protocol_version = client
            .peer()
            .peer_info()
            .ok_or(McpHostError::Start)?
            .protocol_version
            .to_string();
        eprintln!("MCP stdio negotiated {protocol_version}");
        Ok(Self {
            client,
            protocol_version,
        })
    }

    pub fn protocol_version(&self) -> &str {
        &self.protocol_version
    }

    pub async fn list_tools(&self) -> Result<Vec<Tool>, McpHostError> {
        let tools = tokio::time::timeout(RPC_TIMEOUT, self.client.peer().list_all_tools())
            .await
            .map_err(|_| McpHostError::Timeout)??;
        Ok(tools)
    }

    pub async fn call_tool(
        &self,
        name: &str,
        arguments: JsonObject,
    ) -> Result<CallToolResult, McpHostError> {
        let request = CallToolRequestParams::new(name.to_owned()).with_arguments(arguments);
        let result = tokio::time::timeout(RPC_TIMEOUT, self.client.peer().call_tool(request))
            .await
            .map_err(|_| McpHostError::Timeout)??;
        Ok(result)
    }

    pub async fn close(self) -> Result<(), McpHostError> {
        tokio::time::timeout(RPC_TIMEOUT, self.client.cancel())
            .await
            .map_err(|_| McpHostError::Timeout)?
            .map_err(|_| McpHostError::Start)?;
        Ok(())
    }
}
