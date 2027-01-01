//! Network routes (`docs/api.md` "设置页端点").
//!
//! - `GET /api/v1/network/interfaces` — interface list with IPv4/IPv6
//!   addresses and VLAN attachments, parsed from `ip -j -d addr show`.
//!
//! The firewall/certificates/proxy endpoints are still v0.2 placeholders and
//! live in the docs only; this module grows as they are implemented. On a
//! host without `ip` (non-Linux development) the probe fails, which maps to
//! `200 {interfaces: [], warning}` like the filesystems endpoint so the
//! settings page renders an empty table instead of an error.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing::get;
use axum::{Json, Router};
use nastra_platform::{SystemRunner, list_interfaces};

use crate::router::{PERM_NETWORK_READ, authorize};
use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/v1/network/interfaces", get(interfaces))
}

/// `GET /api/v1/network/interfaces`
pub(crate) async fn interfaces(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = authorize(&headers, &state, PERM_NETWORK_READ).await {
        return resp;
    }
    let probed = tokio::task::spawn_blocking(|| list_interfaces(&SystemRunner)).await;
    match probed {
        Ok(Ok(interfaces)) => Json(serde_json::json!({ "interfaces": interfaces })).into_response(),
        Ok(Err(reason)) => Json(serde_json::json!({
            "interfaces": [],
            "warning": reason,
        }))
        .into_response(),
        Err(e) => {
            tracing::warn!(error = %e, "interface probe failed");
            Json(serde_json::json!({ "interfaces": [] })).into_response()
        }
    }
}
