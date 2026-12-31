//! Settings routes: external-service addresses (`docs/modules.md`: "每个外部
//! 服务可以分别填写内网地址和外网地址", link level of v0.1). Stored per
//! module in the settings table; the manifest value is only the default.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use nastra_protocol::{ErrorCode, ExternalUrls};

use crate::router::{authorize_csrf, db_error};
use crate::state::AppState;
use crate::{err, require_auth};

pub fn routes() -> Router<AppState> {
    Router::new().route(
        "/api/v1/settings/external-urls/{module_id}",
        get(get_external_urls).put(put_external_urls),
    )
}

/// Settings key holding the JSON-encoded [`ExternalUrls`] of a module.
pub fn external_urls_key(module_id: &str) -> String {
    format!("external_urls:{module_id}")
}

/// Parse and validate a user-supplied URL set: both fields optional but at
/// least one address, http(s) only.
pub fn parse_external_urls(
    value: &serde_json::Value,
) -> Result<ExternalUrls, (StatusCode, String)> {
    let parsed: ExternalUrls = serde_json::from_value(value.clone()).map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            format!("invalid external urls: {e}"),
        )
    })?;
    let ok = |u: &Option<String>| {
        u.as_ref()
            .is_none_or(|u| u.starts_with("http://") || u.starts_with("https://"))
    };
    if !ok(&parsed.internal) || !ok(&parsed.external) {
        return Err((
            StatusCode::BAD_REQUEST,
            "urls must start with http:// or https://".into(),
        ));
    }
    if parsed.internal.is_none() && parsed.external.is_none() {
        return Err((
            StatusCode::BAD_REQUEST,
            "at least one address is required".into(),
        ));
    }
    Ok(parsed)
}

async fn get_external_urls(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(module_id): Path<String>,
) -> Response {
    if let Err(resp) = require_auth(&headers, &state).await {
        return resp;
    }
    match state.db.get_setting(&external_urls_key(&module_id)).await {
        Ok(Some(json)) => match serde_json::from_str::<ExternalUrls>(&json) {
            Ok(urls) => Json(urls).into_response(),
            Err(_) => err(
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                "stored external urls are invalid",
            ),
        },
        Ok(None) => err(
            StatusCode::NOT_FOUND,
            ErrorCode::ServiceNotFound,
            format!("no external urls configured for module {module_id}"),
        ),
        Err(e) => db_error(e),
    }
}

async fn put_external_urls(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(module_id): Path<String>,
    Json(body): Json<serde_json::Value>,
) -> Response {
    let session = match authorize_csrf(&headers, &state, "settings.write").await {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let urls = match parse_external_urls(&body) {
        Ok(urls) => urls,
        Err((status, message)) => {
            return err(status, ErrorCode::InvalidRequest, message);
        }
    };
    // Only external-service modules can carry addresses.
    let module = state.modules.read().unwrap().get(&module_id).cloned();
    match module {
        None => {
            return err(
                StatusCode::NOT_FOUND,
                ErrorCode::ServiceNotFound,
                format!("module {module_id} not found"),
            );
        }
        Some(m)
            if m.provider != "external" && m.state != nastra_protocol::ModuleState::External =>
        {
            return err(
                StatusCode::BAD_REQUEST,
                ErrorCode::InvalidRequest,
                format!("module {module_id} is not an external service"),
            );
        }
        Some(_) => {}
    }
    let json = serde_json::to_string(&urls).unwrap_or_default();
    if let Err(e) = state
        .db
        .set_setting(&external_urls_key(&module_id), &json)
        .await
    {
        return db_error(e);
    }
    tracing::info!(user = %session.username, module = %module_id, "audit: external urls updated");
    apply_external_urls(&state, &module_id, urls);
    Json(serde_json::json!({ "ok": true })).into_response()
}

/// Merge stored addresses into the live module summary.
pub fn apply_external_urls(state: &AppState, module_id: &str, urls: ExternalUrls) {
    if let Some(module) = state.modules.write().unwrap().get_mut(module_id) {
        module.external_urls = Some(urls);
    }
}

/// Restore manifest-declared defaults for every module that has no user
/// setting; called once at startup after manifests load.
pub async fn load_stored_external_urls(state: &AppState) -> Result<(), nastra_core::db::DbError> {
    let ids: Vec<String> = state.modules.read().unwrap().keys().cloned().collect();
    for id in ids {
        let key = external_urls_key(&id);
        if let Some(json) = state.db.get_setting(&key).await?
            && let Ok(urls) = serde_json::from_str::<ExternalUrls>(&json)
        {
            apply_external_urls(state, &id, urls);
        }
    }
    Ok(())
}
