//! Browser-session routes (`docs/api.md`, 「设备令牌、会话与账号」).
//!
//! A signed-in user lists their own live sessions and revokes any of them
//! except the one making the request — a session cannot end itself here
//! (`web/packages/api/src/types.ts`: `current` cannot revoke itself). The
//! stored id is the hash of the cookie value, so it is safe to expose and to
//! accept back on `DELETE`.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use nastra_protocol::ErrorCode;
use serde_json::{Value, json};

use crate::router::{db_error, now_seconds};
use crate::state::AppState;
use crate::{err, require_auth, require_csrf};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/auth/sessions", get(list_sessions))
        .route(
            "/api/v1/auth/sessions/{id}",
            axum::routing::delete(revoke_session),
        )
}

/// Wire shape of one session (`web/packages/api/src/types.ts`: `Session`).
fn session_json(record: &nastra_core::db::SessionRecord, current_id: &str) -> Value {
    json!({
        "id": record.id,
        "created_at": record.created_at,
        "last_seen_at": record.last_seen_at,
        "user_agent": record.user_agent,
        "current": !current_id.is_empty() && record.id == current_id,
    })
}

async fn list_sessions(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let session = match require_auth(&headers, &state).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let records = match state
        .db
        .list_user_sessions(&session.username, now_seconds())
        .await
    {
        Ok(records) => records,
        Err(e) => return db_error(e),
    };
    let sessions: Vec<Value> = records
        .iter()
        .map(|record| session_json(record, &session.id))
        .collect();
    Json(json!({ "sessions": sessions })).into_response()
}

async fn revoke_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    // Revoking is a state-changing call: CSRF applies like every other write.
    let session = match require_csrf(&headers, &state).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let record = match state.db.session_by_id(&id, now_seconds()).await {
        Ok(record) => record,
        Err(e) => return db_error(e),
    };
    // Unknown, expired, or another user's session all answer 404 so the
    // endpoint cannot be used to enumerate sessions (docs/api.md: ordinary
    // users only operate on their own records).
    let Some(record) = record.filter(|record| record.username == session.username) else {
        return err(
            StatusCode::NOT_FOUND,
            ErrorCode::NotFound,
            "session not found",
        );
    };
    if !session.id.is_empty() && record.id == session.id {
        return err(
            StatusCode::BAD_REQUEST,
            ErrorCode::InvalidRequest,
            "the current session cannot revoke itself",
        );
    }
    match state.db.delete_session(&record.id).await {
        Ok(_) => {
            tracing::info!(user = %session.username, "audit: session revoked");
            StatusCode::NO_CONTENT.into_response()
        }
        Err(e) => db_error(e),
    }
}
