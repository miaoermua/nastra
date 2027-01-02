//! nastra MCP Server
//!
//! Exposes nastra NAS management capabilities via the Model Context Protocol.
//! Calls the nastra web API with device-token Bearer auth (`NASTRA_MCP_TOKEN`,
//! base URL via `NASTRA_MCP_BASE_URL`, default http://127.0.0.1:8088).

use rmcp::{model::*, tool, transport::stdio, Error as McpError, ServerHandler, ServiceExt};
use tracing_subscriber::{fmt, EnvFilter};

mod config;
mod format;

use config::McpConfig;

#[derive(Debug, Clone)]
pub struct NostraMcpServer {
    config: McpConfig,
}

#[tool(tool_box)]
impl NostraMcpServer {
    #[tool(
        description = "Create a format plan for a block device (safe, read-only). Returns a plan_id for the apply phase."
    )]
    async fn format_plan(
        &self,
        #[tool(aggr)] args: format::FormatPlanArgs,
    ) -> Result<CallToolResult, McpError> {
        format::format_plan(&self.config, args).await
    }

    #[tool(description = "Apply a format plan (DESTRUCTIVE). Requires explicit confirmed=true.")]
    async fn format_apply(
        &self,
        #[tool(aggr)] args: format::FormatApplyArgs,
    ) -> Result<CallToolResult, McpError> {
        format::format_apply(&self.config, args).await
    }
}

#[tool(tool_box)]
impl ServerHandler for NostraMcpServer {
    fn get_info(&self) -> ServerInfo {
        ServerInfo {
            protocol_version: ProtocolVersion::LATEST,
            capabilities: ServerCapabilities::builder().enable_tools().build(),
            server_info: Implementation {
                name: "nastra".into(),
                version: env!("CARGO_PKG_VERSION").into(),
            },
            instructions: Some("nastra NAS management via MCP. Use format_plan then format_apply with confirmed=true.".into()),
        }
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    fmt().with_env_filter(EnvFilter::from_default_env()).init();

    let config = McpConfig::from_env();
    if !config.is_configured() {
        tracing::warn!(
            "no device token configured; tool calls will fail until {} is set",
            config::TOKEN_ENV
        );
    } else {
        tracing::info!(target = %config.base_url, "nastra-mcp configured with device token");
    }

    let server = NostraMcpServer { config };
    let running = server.serve(stdio()).await?;
    running.waiting().await?;
    Ok(())
}
