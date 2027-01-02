//! v0.2 API route modules (`docs/api.md`).
//!
//! Each module lives in its own file and is mounted next to the v0.1 routes
//! in [`crate::router`]. Every handler authenticates the caller, checks the
//! coarse module permission and requires the `x-nastra-csrf` header on
//! state-changing calls.

pub mod auth_tokens;
pub mod files;
pub mod format;
pub mod mcp;
pub mod mounts;
pub mod network;
pub mod notifications;
pub mod passkeys;
pub mod power;
pub mod rbac;
pub mod resources;
pub mod services;
pub mod sessions;
pub mod settings;
pub mod shares;
pub mod storage;
pub mod system;
pub mod tls;
pub mod two_factor;

#[cfg(test)]
mod tests;

use axum::Router;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use nastra_core::db::{DbError, Role};
use nastra_protocol::ErrorCode;

use crate::state::{AppState, Session};
use crate::{err, require_auth, require_csrf};

/// Coarse API permissions (docs/access.md: admins do everything, ordinary
/// users get the read-only side of every module).
pub const PERM_SERVICES_READ: &str = "system.services.read";
pub const PERM_SERVICES_MANAGE: &str = "system.services.manage";
pub const PERM_RESOURCES_READ: &str = "system.resources.read";
/// Power management: cpufreq / disk standby state is readable by ordinary
/// users, applying changes is admin-only (`.manage`).
pub const PERM_POWER_READ: &str = "system.power.read";
pub const PERM_POWER_MANAGE: &str = "system.power.manage";
pub const PERM_STORAGE_READ: &str = "storage.disks.read";
pub const PERM_STORAGE_WRITE: &str = "storage.disks.write";
/// Network status (interfaces/addresses): readable by ordinary users.
pub const PERM_NETWORK_READ: &str = "system.network.read";
/// Network configuration (certificates, TLS entry points): admin only.
pub const PERM_NETWORK_WRITE: &str = "system.network.manage";
pub const PERM_NOTIFICATIONS_READ: &str = "notifications.read";
pub const PERM_NOTIFICATIONS_WRITE: &str = "notifications.write";
pub const PERM_FILES_READ: &str = "files.read";
pub const PERM_FILES_WRITE: &str = "files.write";
pub const PERM_SHARES_READ: &str = "shares.read";
pub const PERM_SHARES_WRITE: &str = "shares.write";
/// Coarse permission guarding the generic out-of-process module proxy.
pub const PERM_MODULE_PROXY: &str = "modules.proxy";
/// Calling the tools of the embedded MCP endpoint (`/mcp`).
pub const PERM_MCP_INVOKE: &str = "mcp.tools.invoke";

/// All v0.2 routes, to be merged into the main router.
pub fn routes() -> Router<AppState> {
    Router::new()
        .merge(crate::modules_proxy::routes())
        .merge(auth_tokens::routes())
        .merge(passkeys::routes())
        .merge(two_factor::routes())
        .merge(sessions::routes())
        .merge(rbac::routes())
        .merge(settings::routes())
        .merge(services::routes())
        .merge(resources::routes())
        .merge(power::routes())
        .merge(notifications::routes())
        .merge(files::routes())
        .merge(storage::routes())
        .merge(system::routes())
        .merge(shares::routes())
        .merge(mounts::routes())
        .merge(format::routes())
        .merge(mcp::routes())
        .merge(network::routes())
        .merge(tls::routes())
}

/// Map a database failure onto the shared error body.
pub fn db_error(error: DbError) -> Response {
    tracing::error!(%error, "database error");
    err(
        StatusCode::INTERNAL_SERVER_ERROR,
        ErrorCode::Internal,
        "internal storage error",
    )
}

/// Whether `role` grants `permission`. Admins hold every permission; ordinary
/// users may read, while `.manage` / `.write` permissions stay admin-only
/// (`docs/access.md`: two-level roles, module permissions are fine-grained on
/// top).
pub fn role_allows(role: Role, permission: &str) -> bool {
    match role {
        Role::Admin => true,
        Role::User => !permission.ends_with(".manage") && !permission.ends_with(".write"),
    }
}

async fn lookup_permission(
    session: Session,
    state: &AppState,
    permission: &str,
) -> Result<Session, Response> {
    let user = match state.db.user_by_name(&session.username).await {
        Ok(Some(user)) => user,
        Ok(None) => {
            return Err(err(
                StatusCode::UNAUTHORIZED,
                ErrorCode::Unauthorized,
                "login required",
            ));
        }
        Err(e) => return Err(db_error(e)),
    };
    if !role_allows(user.role, permission) {
        return Err(err(
            StatusCode::FORBIDDEN,
            ErrorCode::Forbidden,
            format!("permission {permission} required"),
        ));
    }
    Ok(session)
}

/// Authenticate a read-only request and check `permission`.
pub(crate) async fn authorize(
    headers: &HeaderMap,
    state: &AppState,
    permission: &str,
) -> Result<Session, Response> {
    let session = require_auth(headers, state).await?;
    lookup_permission(session, state, permission).await
}

/// Authenticate a state-changing request: CSRF header + `permission`.
pub(crate) async fn authorize_csrf(
    headers: &HeaderMap,
    state: &AppState,
    permission: &str,
) -> Result<Session, Response> {
    let session = require_csrf(headers, state).await?;
    lookup_permission(session, state, permission).await
}

/// Reject requests when a module is disabled or unavailable
/// (`MODULE_DISABLED` / `MODULE_UNAVAILABLE`, docs/api.md "模块开关").
pub fn require_module(state: &AppState, id: &str) -> Result<(), Response> {
    use nastra_protocol::ModuleState;
    let modules = state.modules.read().unwrap();
    match modules.get(id) {
        None => Err(err(
            StatusCode::NOT_FOUND,
            ErrorCode::ServiceNotFound,
            format!("module {id} not found"),
        )),
        Some(module) if module.state == ModuleState::Unavailable => {
            let reason = module
                .reason
                .clone()
                .unwrap_or_else(|| format!("module {id} is unavailable"));
            Err(err(
                StatusCode::SERVICE_UNAVAILABLE,
                ErrorCode::ModuleUnavailable,
                reason,
            ))
        }
        Some(module) if module.state == ModuleState::Disabled => Err(err(
            StatusCode::FORBIDDEN,
            ErrorCode::ModuleDisabled,
            format!("module {id} is disabled"),
        )),
        Some(_) => Ok(()),
    }
}

/// Build a JSON response with an explicit status code.
pub fn json_with_status<T: serde::Serialize>(status: StatusCode, body: &T) -> Response {
    (status, axum::Json(body)).into_response()
}

/// Current unix time in seconds.
pub fn now_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
