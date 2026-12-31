//! Notification routes (`docs/api.md`, "通知").
//!
//! - `GET    /api/v1/notifications` — current user's notifications, paged,
//!   with an `unread` filter and the server-side `unread_count`
//! - `PATCH  /api/v1/notifications/{id}/read` — mark one read
//! - `POST   /api/v1/notifications/read-all` — mark all read
//! - `DELETE /api/v1/notifications` — clear the current user's notifications
//! - `GET    /api/v1/notifications/stream` — SSE, event name `notification.new`
//!
//! Notifications are stored in the `notifications` table (migration 4) and
//! fanned out to SSE subscribers through `AppState::notification_events`.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use nastra_core::db::NotificationRecord;
use nastra_protocol::ErrorCode;
use serde::{Deserialize, Serialize};
use std::convert::Infallible;
use tokio_stream::StreamExt;
use tokio_stream::wrappers::BroadcastStream;

use crate::err;
use crate::router::{
    PERM_NOTIFICATIONS_READ, PERM_NOTIFICATIONS_WRITE, authorize, authorize_csrf, db_error,
    now_seconds,
};
use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/notifications", get(list).delete(clear))
        .route("/api/v1/notifications/{id}/read", patch(mark_read))
        .route("/api/v1/notifications/read-all", post(mark_all_read))
        .route("/api/v1/notifications/stream", get(stream))
        .route("/api/v1/notifications/clear", post(clear))
}

/// Notification severity (`docs/api.md`: `info` / `warning` / `error`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationLevel {
    Info,
    Warning,
    Error,
}

impl NotificationLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Warning => "warning",
            Self::Error => "error",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "info" => Some(Self::Info),
            "warning" => Some(Self::Warning),
            "error" => Some(Self::Error),
            _ => None,
        }
    }
}

/// One notification as sent to clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationItem {
    pub id: String,
    pub title: String,
    pub body: String,
    pub created_at: u64,
    pub read: bool,
    pub level: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    /// Owner of the notification; never serialized, used to route SSE frames.
    #[serde(skip)]
    pub username: String,
}

impl From<NotificationRecord> for NotificationItem {
    fn from(record: NotificationRecord) -> Self {
        Self {
            id: record.id,
            title: record.title,
            body: record.body,
            created_at: record.created_at,
            read: record.read,
            level: record.level,
            link: record.link,
            username: record.username,
        }
    }
}

/// Persist a notification for `username` and push it to SSE subscribers.
pub(crate) async fn notify(
    state: &AppState,
    username: &str,
    level: NotificationLevel,
    title: &str,
    body: &str,
    link: Option<&str>,
) -> Result<NotificationItem, nastra_core::db::DbError> {
    let record = NotificationRecord {
        id: format!("ntf-{}", uuid::Uuid::new_v4().simple()),
        username: username.to_string(),
        title: title.to_string(),
        body: body.to_string(),
        created_at: now_seconds(),
        read: false,
        level: level.as_str().to_string(),
        link: link.map(str::to_string),
    };
    state.db.insert_notification(&record).await?;
    let item = NotificationItem::from(record);
    // No subscribers is fine: the item is already stored.
    let _ = state.notification_events.send(item.clone());
    Ok(item)
}

/// Query parameters of `GET /api/v1/notifications`.
#[derive(Debug, Default, Deserialize)]
pub struct ListQuery {
    pub limit: Option<u32>,
    pub cursor: Option<String>,
    pub unread: Option<bool>,
}

/// Body of `GET /api/v1/notifications`.
#[derive(Debug, Serialize)]
pub struct NotificationList {
    pub items: Vec<NotificationItem>,
    pub unread_count: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

/// Default page size when `limit` is omitted.
pub const DEFAULT_LIMIT: u32 = 20;
/// Largest accepted page size.
pub const MAX_LIMIT: u32 = 100;

pub fn effective_limit(limit: Option<u32>) -> u32 {
    limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT)
}

/// `GET /api/v1/notifications`
pub(crate) async fn list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListQuery>,
) -> Response {
    let session = match authorize(&headers, &state, PERM_NOTIFICATIONS_READ).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let unread_only = query.unread.unwrap_or(false);
    let (records, next_cursor) = match state
        .db
        .list_notifications(
            &session.username,
            unread_only,
            effective_limit(query.limit),
            query.cursor.as_deref(),
        )
        .await
    {
        Ok(page) => page,
        Err(e) => return db_error(e),
    };
    let unread_count = match state.db.unread_notification_count(&session.username).await {
        Ok(count) => count,
        Err(e) => return db_error(e),
    };
    Json(NotificationList {
        items: records.into_iter().map(NotificationItem::from).collect(),
        unread_count,
        next_cursor,
    })
    .into_response()
}

/// `PATCH /api/v1/notifications/{id}/read`
pub(crate) async fn mark_read(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let session = match authorize_csrf(&headers, &state, PERM_NOTIFICATIONS_WRITE).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    match state
        .db
        .mark_notification_read(&session.username, &id)
        .await
    {
        Ok(true) => {}
        Ok(false) => {
            return err(
                StatusCode::NOT_FOUND,
                ErrorCode::InvalidRequest,
                format!("notification {id} not found"),
            );
        }
        Err(e) => return db_error(e),
    }
    let unread_count = match state.db.unread_notification_count(&session.username).await {
        Ok(count) => count,
        Err(e) => return db_error(e),
    };
    Json(serde_json::json!({ "ok": true, "id": id, "unread_count": unread_count })).into_response()
}

/// `POST /api/v1/notifications/read-all`
pub(crate) async fn mark_all_read(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let session = match authorize_csrf(&headers, &state, PERM_NOTIFICATIONS_WRITE).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    match state
        .db
        .mark_all_notifications_read(&session.username)
        .await
    {
        Ok(updated) => Json(serde_json::json!({
            "ok": true,
            "updated": updated,
            "unread_count": 0,
        }))
        .into_response(),
        Err(e) => db_error(e),
    }
}

/// `DELETE /api/v1/notifications` (also `POST /api/v1/notifications/clear`)
pub(crate) async fn clear(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let session = match authorize_csrf(&headers, &state, PERM_NOTIFICATIONS_WRITE).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    match state.db.delete_notifications(&session.username).await {
        Ok(deleted) => {
            Json(serde_json::json!({ "ok": true, "deleted": deleted, "unread_count": 0 }))
                .into_response()
        }
        Err(e) => db_error(e),
    }
}

/// `GET /api/v1/notifications/stream` — SSE frames named `notification.new`
/// carrying one notification each, scoped to the signed-in user.
pub(crate) async fn stream(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let session = match authorize(&headers, &state, PERM_NOTIFICATIONS_READ).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let username = session.username;
    let rx = state.notification_events.subscribe();
    let stream = BroadcastStream::new(rx).filter_map(move |item| match item {
        Ok(item) if item.username == username => Some(Ok::<_, Infallible>(
            SseEvent::default()
                .event("notification.new")
                .json_data(&item)
                .unwrap_or_default(),
        )),
        _ => None,
    });
    Sse::new(stream)
        .keep_alive(KeepAlive::default())
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_round_trip() {
        for (level, wire) in [
            (NotificationLevel::Info, "info"),
            (NotificationLevel::Warning, "warning"),
            (NotificationLevel::Error, "error"),
        ] {
            assert_eq!(level.as_str(), wire);
            assert_eq!(NotificationLevel::parse(wire), Some(level));
        }
        assert_eq!(NotificationLevel::parse("fatal"), None);
    }

    #[test]
    fn limit_defaults_and_clamps() {
        assert_eq!(effective_limit(None), DEFAULT_LIMIT);
        assert_eq!(effective_limit(Some(0)), 1);
        assert_eq!(effective_limit(Some(5)), 5);
        assert_eq!(effective_limit(Some(10_000)), MAX_LIMIT);
    }

    #[test]
    fn item_serializes_documented_fields_without_owner() {
        let item = NotificationItem {
            id: "ntf-1".into(),
            title: "任务完成".into(),
            body: "system.upgrade 已完成".into(),
            created_at: 1_798_700_000,
            read: false,
            level: "info".into(),
            link: Some("/app/services".into()),
            username: "admin".into(),
        };
        let value = serde_json::to_value(&item).unwrap();
        assert_eq!(value["id"], "ntf-1");
        assert_eq!(value["read"], false);
        assert_eq!(value["level"], "info");
        assert_eq!(value["link"], "/app/services");
        assert!(value.get("username").is_none());
    }
}
