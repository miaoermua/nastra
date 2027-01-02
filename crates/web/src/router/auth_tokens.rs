//! Device token management routes (`docs/api.md`, "设备令牌、会话与账号").
//!
//! CLI and standalone clients authenticate with `Authorization: Bearer
//! <token>`; one token per device, revocable individually. The raw token is
//! shown once at creation; only its SHA-256 digest is stored.

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get};
use axum::{Json, Router};
use nastra_core::db::DeviceTokenRecord;
use serde::Deserialize;

use crate::router::{db_error, json_with_status};
use crate::state::{AppState, Session};
use crate::{err, require_auth};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/auth/device-tokens",
            get(list_device_tokens).post(create_device_token),
        )
        .route(
            "/api/v1/auth/device-tokens/{id}",
            delete(revoke_device_token),
        )
}

/// Authenticate via `Authorization: Bearer <token>` (docs/api.md). Returns
/// the session-like identity of the token owner, or `None` when the header is
/// absent or the token is unknown/revoked.
pub async fn bearer_session(headers: &HeaderMap, state: &AppState) -> Option<Session> {
    let value = headers
        .get(axum::http::header::AUTHORIZATION)?
        .to_str()
        .ok()?;
    let token = value.strip_prefix("Bearer ")?.trim();
    if token.is_empty() {
        return None;
    }
    let record = state
        .db
        .device_token_by_hash(&crate::state::hash_secret(token))
        .await
        .ok()??;
    Some(Session {
        username: record.username,
        // Bearer clients sign every request themselves; CSRF does not apply.
        csrf_token: String::new(),
        expires_at: 0,
        // Bearer clients are not browser sessions; they never match `current`.
        id: String::new(),
    })
}

#[derive(Debug, Deserialize)]
pub struct CreateTokenBody {
    pub name: String,
}

async fn list_device_tokens(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let session = match require_auth(&headers, &state).await {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    match state.db.list_device_tokens(&session.username).await {
        Ok(tokens) => Json(serde_json::json!({
            "tokens": tokens
                .iter()
                .map(|t| serde_json::json!({
                    "id": t.id,
                    "created_at": t.created_at,
                }))
                .collect::<Vec<_>>()
        }))
        .into_response(),
        Err(e) => db_error(e),
    }
}

async fn create_device_token(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<CreateTokenBody>,
) -> Response {
    let session = match require_auth(&headers, &state).await {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let name = body.name.trim();
    if name.is_empty() || name.len() > 100 {
        return err(
            StatusCode::BAD_REQUEST,
            nastra_protocol::ErrorCode::InvalidRequest,
            "token name must be 1..=100 characters",
        );
    }
    let raw = format!(
        "nst-{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let record = DeviceTokenRecord {
        id: format!("tok-{}", uuid::Uuid::new_v4().simple()),
        username: session.username.clone(),
        token_hash: crate::state::hash_secret(&raw),
        created_at: crate::router::now_seconds(),
        revoked: false,
    };
    if let Err(e) = state.db.create_device_token(&record).await {
        return db_error(e);
    }
    tracing::info!(user = %session.username, "audit: device token issued");
    json_with_status(
        StatusCode::CREATED,
        &serde_json::json!({
            // The docs name the fields `token` and `secret`; the raw value is
            // returned exactly once.
            "token": raw,
            "secret": raw,
            "id": record.id,
            "name": name,
        }),
    )
}

async fn revoke_device_token(
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Response {
    let session = match require_auth(&headers, &state).await {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    // Only the owner may revoke their own token (admins manage through the
    // revoke-all path in a later version).
    match state.db.device_token_by_id(&id).await {
        Ok(Some(record)) if record.username != session.username => {
            return err(
                StatusCode::NOT_FOUND,
                nastra_protocol::ErrorCode::ServiceNotFound,
                format!("device token {id} not found"),
            );
        }
        Ok(_) => {}
        Err(e) => return db_error(e),
    }
    match state.db.revoke_device_token(&id).await {
        Ok(true) => {
            tracing::info!(user = %session.username, token = %id, "audit: device token revoked");
            Json(serde_json::json!({ "ok": true })).into_response()
        }
        Ok(false) => err(
            StatusCode::NOT_FOUND,
            nastra_protocol::ErrorCode::ServiceNotFound,
            format!("device token {id} not found"),
        ),
        Err(e) => db_error(e),
    }
}
