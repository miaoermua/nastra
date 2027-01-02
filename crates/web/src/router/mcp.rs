//! Embedded MCP endpoint (`docs/api.md` "MCP"): streamable HTTP at `/mcp`.
//!
//! MCP used to be a separate stdio crate that called the REST API over
//! loopback with a device token. It now lives inside nastra-web, so users get
//! it with the package they already install and the tools share the REST
//! implementation (`router::format`) instead of re-deriving its checks.
//!
//! Design decisions:
//!
//! - **Bearer device token only.** `/mcp` is a machine endpoint: an
//!   `Authorization: Bearer <device token>` header is required (no cookie
//!   session, no CSRF header — a bearer client signs every request itself and
//!   has no CSRF token to echo).
//! - **Permission `mcp.tools.invoke`** is checked per request through the
//!   computed effective permissions, so a read-only account cannot call the
//!   tools even with a token of its own.
//! - **Stateless.** Every request is served on its own: nothing is remembered
//!   between requests, so there is no session a different caller could reuse
//!   and nothing to expire. `format_plan` -> `format_apply` works across two
//!   requests because the *plan* is stored in the server-side plan store
//!   (`state.plans`), not in an MCP session.
//! - **`confirmed=true` is convenience, never authority**: the format core
//!   re-checks permission, plan fingerprint and the `confirm` token.

use std::sync::Arc;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use nastra_platform::confirmation_token;
use nastra_protocol::ErrorCode;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig};
use rmcp::schemars;
use rmcp::schemars::JsonSchema;
use rmcp::transport::streamable_http_server::session::never::NeverSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ErrorData as McpError, ServerHandler, tool, tool_handler, tool_router};
use serde::Deserialize;

use crate::err;
use crate::router::auth_tokens::bearer_session;
use crate::router::format::{FormatFailure, apply_format_plan, create_format_plan};
use crate::router::{PERM_MCP_INVOKE, db_error};
use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    // The streamable HTTP transport posts JSON-RPC to one URL; `any` lets rmcp
    // answer GET/DELETE itself (405 + `Allow` in stateless mode) instead of
    // letting them fall through to the SPA fallback. The trailing-slash form
    // is registered too: clients are configured with either spelling.
    Router::new()
        .route("/mcp", any(mcp_endpoint))
        .route("/mcp/", any(mcp_endpoint))
}

/// Authorize one `/mcp` request: a device-token Bearer header (no cookie
/// session) whose owner holds `mcp.tools.invoke`. Returns the username the
/// tools act as; failures are the standard `{code, message}` error bodies.
async fn authorize_mcp(headers: &HeaderMap, state: &AppState) -> Result<String, Response> {
    let session = bearer_session(headers, state).await.ok_or_else(|| {
        // No `WWW-Authenticate` on purpose: MCP clients read it as an OAuth
        // challenge and would start a discovery flow this server does not have.
        err(
            StatusCode::UNAUTHORIZED,
            ErrorCode::Unauthorized,
            "device token required",
        )
    })?;
    let effective = match state.db.effective_permissions(&session.username).await {
        Ok(effective) => effective,
        Err(e) => return Err(db_error(e)),
    };
    if !effective.wildcard && !effective.permissions.iter().any(|p| p == PERM_MCP_INVOKE) {
        return Err(err(
            StatusCode::FORBIDDEN,
            ErrorCode::Forbidden,
            format!("permission {PERM_MCP_INVOKE} required"),
        ));
    }
    Ok(session.username)
}

/// `POST /mcp` (and the transport's GET/DELETE): authorize, then hand the
/// request to the streamable HTTP service.
async fn mcp_endpoint(State(state): State<AppState>, request: Request) -> Response {
    let username = match authorize_mcp(request.headers(), &state).await {
        Ok(username) => username,
        Err(resp) => return resp,
    };
    // Stateless: the service exists for this request only, so the identity
    // captured in the factory is exactly this caller's.
    let service = StreamableHttpService::new(
        {
            let state = state.clone();
            move || Ok(NastraMcp::new(state.clone(), username.clone()))
        },
        Arc::new(NeverSessionManager::default()),
        StreamableHttpServerConfig::default()
            .with_legacy_session_mode(false)
            .with_json_response(true)
            // The NAS is reached by whatever hostname or IP the user
            // configured, so rmcp's loopback-only Host allowlist (DNS
            // rebinding protection for ambient-credential servers) would only
            // break real deployments: every request here carries an explicit
            // bearer token instead.
            .disable_allowed_hosts(),
    );
    service.handle(request).await.into_response()
}

/// Map a format-core failure onto tool-level error text: the status and the
/// message the REST endpoint would return, so an agent sees the real reason.
fn tool_failure(tool: &str, failure: &FormatFailure) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(format!(
        "{tool} failed ({}): {}",
        failure.status.as_u16(),
        failure.message
    ))])
}

/// One MCP server instance: serves exactly one authenticated request.
#[derive(Clone)]
struct NastraMcp {
    state: AppState,
    /// Owner of the device token that authenticated this request; audit lines
    /// and the shared format core attribute the call to it.
    username: String,
    tool_router: ToolRouter<Self>,
}

impl NastraMcp {
    fn new(state: AppState, username: String) -> Self {
        Self {
            state,
            username,
            tool_router: Self::tool_router(),
        }
    }
}

/// Arguments of `format_plan`.
#[derive(Debug, Deserialize, JsonSchema)]
struct FormatPlanArgs {
    /// Block device path (e.g. "/dev/sdb1" or "sdb1").
    device: String,
    /// Filesystem type: ext4, xfs, btrfs, vfat.
    fstype: String,
    /// Optional volume label (max 32 printable ASCII chars).
    #[serde(default)]
    label: Option<String>,
}

/// Arguments of `format_apply`.
#[derive(Debug, Deserialize, JsonSchema)]
struct FormatApplyArgs {
    /// Plan ID returned by format_plan.
    plan_id: String,
    /// Target device (must match the plan).
    device: String,
    /// Filesystem type (must match the plan).
    fstype: String,
    /// Optional label (must match the plan).
    #[serde(default)]
    label: Option<String>,
    /// Explicit user confirmation. Must be true to proceed; a missing value
    /// behaves like `false` so the caller gets the confirmation hint.
    #[serde(default)]
    confirmed: bool,
}

#[tool_router]
impl NastraMcp {
    /// Create a format plan (safe, read-only).
    #[tool(
        description = "Create a format plan for a block device (safe, read-only). Returns a plan_id for the apply phase."
    )]
    async fn format_plan(
        &self,
        Parameters(args): Parameters<FormatPlanArgs>,
    ) -> Result<CallToolResult, McpError> {
        tracing::info!(
            tool = "format_plan",
            user = %self.username,
            device = %args.device,
            fstype = %args.fstype,
            "audit: mcp tool call"
        );
        // The plan carries the same second confirmation as the REST call: the
        // token is the device name, which the tool derives from the path.
        let confirm = confirmation_token(&args.device);
        match create_format_plan(
            &self.state,
            &self.username,
            &args.device,
            &args.fstype,
            args.label.as_deref(),
            &confirm,
        )
        .await
        {
            Ok(plan) => Ok(CallToolResult::success(vec![ContentBlock::json(
                serde_json::json!({
                    "ok": true,
                    "message": "Plan created. Review warnings, then call format_apply with confirmed=true.",
                    "plan": plan,
                    "requires_confirmation": true,
                }),
            )?])),
            Err(failure) => Ok(tool_failure("format_plan", &failure)),
        }
    }

    /// Apply a previously created plan (DESTRUCTIVE).
    #[tool(description = "Apply a format plan (DESTRUCTIVE). Requires explicit confirmed=true.")]
    async fn format_apply(
        &self,
        Parameters(args): Parameters<FormatApplyArgs>,
    ) -> Result<CallToolResult, McpError> {
        tracing::info!(
            tool = "format_apply",
            user = %self.username,
            device = %args.device,
            fstype = %args.fstype,
            plan = %args.plan_id,
            "audit: mcp tool call"
        );
        // UX-level gating only: the format core independently re-checks the
        // permission, the plan fingerprint and its own `confirm` token.
        if !args.confirmed {
            return Ok(CallToolResult::error(vec![ContentBlock::text(
                "requires_confirmation: Operation requires explicit user confirmation. Set confirmed=true to proceed.",
            )]));
        }
        let confirm = confirmation_token(&args.device);
        match apply_format_plan(
            &self.state,
            &self.username,
            &args.plan_id,
            &args.device,
            &args.fstype,
            args.label.as_deref(),
            &confirm,
        )
        .await
        {
            Ok(result) => Ok(CallToolResult::success(vec![ContentBlock::json(
                serde_json::json!({
                    "ok": true,
                    "message": "Format completed successfully.",
                    "result": result,
                }),
            )?])),
            Err(failure) => Ok(tool_failure("format_apply", &failure)),
        }
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for NastraMcp {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("nastra", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "Nastra NAS management. Storage format is two-phase: format_plan is read-only and returns a plan_id, format_apply is destructive and needs confirmed=true.",
            )
    }
}
