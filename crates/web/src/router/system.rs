//! System backup routes (`docs/api.md` "备份与恢复"): the auto-backup settings
//! and the managed `.tar.zst` archives on this host.
//!
//! Backups are the archives from [`nastra_core::db::archive`]: the database
//! snapshot plus the `/etc/nastra` config tree, the certificate directory and
//! a manifest. Listing and downloading read the managed directories under
//! `<data_dir>/backups`; creating takes a manual archive right away and
//! imposes no plan step (a backup is a non-destructive snapshot, unlike the
//! offline restore in `docs/features.md`, which stays a CLI operation).

use axum::Json;
use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get};
use nastra_core::db::backup::{self, BackupFile, BackupKind, BackupSettings, parse_backup_time};
use nastra_protocol::ErrorCode;
use serde::Deserialize;
use std::time::SystemTime;

use crate::backup_schedule::archive_paths;
use crate::err;
use crate::router::{authorize, authorize_csrf, db_error};
use crate::state::AppState;

/// Reading the backup settings and the backup list/downloading.
pub const PERM_BACKUP_READ: &str = "system.backup.read";
/// Changing the settings, taking a backup and deleting one (admin only).
pub const PERM_BACKUP_MANAGE: &str = "system.backup.manage";

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/system/backup-settings",
            get(get_backup_settings).put(put_backup_settings),
        )
        .route(
            "/api/v1/system/backups",
            get(list_backups).post(create_backup),
        )
        .route("/api/v1/system/backups/{name}", delete(delete_backup))
        .route(
            "/api/v1/system/backups/{name}/download",
            get(download_backup),
        )
}

/// Request body of `PUT /api/v1/system/backup-settings`: either field may be
/// sent alone, but not neither.
#[derive(Debug, Deserialize)]
struct BackupSettingsUpdate {
    #[serde(default)]
    auto_enabled: Option<bool>,
    #[serde(default)]
    time: Option<String>,
}

/// One backup as the API shows it.
fn entry_json(file: &BackupFile) -> serde_json::Value {
    serde_json::json!({
        "name": file.name,
        "kind": file.kind.as_str(),
        "size": file.size,
        "created_at": file.created_at,
    })
}

/// `GET /api/v1/system/backup-settings`
async fn get_backup_settings(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = authorize(&headers, &state, PERM_BACKUP_READ).await {
        return resp;
    }
    match state.db.backup_settings().await {
        Ok(settings) => Json(settings).into_response(),
        Err(e) => db_error(e),
    }
}

/// `PUT /api/v1/system/backup-settings`
async fn put_backup_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<serde_json::Value>,
) -> Response {
    let session = match authorize_csrf(&headers, &state, PERM_BACKUP_MANAGE).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let update: BackupSettingsUpdate = match serde_json::from_value(body) {
        Ok(update) => update,
        Err(e) => {
            return err(
                StatusCode::BAD_REQUEST,
                ErrorCode::InvalidRequest,
                format!("invalid backup settings: {e}"),
            );
        }
    };
    if update.auto_enabled.is_none() && update.time.is_none() {
        return err(
            StatusCode::BAD_REQUEST,
            ErrorCode::InvalidRequest,
            "at least one of auto_enabled or time is required",
        );
    }
    if let Some(time) = &update.time
        && parse_backup_time(time).is_none()
    {
        return err(
            StatusCode::BAD_REQUEST,
            ErrorCode::InvalidRequest,
            format!("time must be HH:MM in 24-hour local time, got {time:?}"),
        );
    }
    let mut settings: BackupSettings = match state.db.backup_settings().await {
        Ok(settings) => settings,
        Err(e) => return db_error(e),
    };
    if let Some(auto_enabled) = update.auto_enabled {
        settings.auto_enabled = auto_enabled;
    }
    if let Some(time) = update.time {
        settings.time = time;
    }
    if let Err(e) = state.db.set_backup_settings(&settings).await {
        return db_error(e);
    }
    tracing::info!(
        user = %session.username,
        auto_enabled = settings.auto_enabled,
        time = %settings.time,
        "audit: backup settings updated"
    );
    Json(settings).into_response()
}

/// `GET /api/v1/system/backups` — every managed backup, newest first.
async fn list_backups(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = authorize(&headers, &state, PERM_BACKUP_READ).await {
        return resp;
    }
    let backups: Vec<serde_json::Value> = backup::list_backups(&state.data_dir())
        .iter()
        .map(entry_json)
        .collect();
    Json(backups).into_response()
}

/// `POST /api/v1/system/backups` — take a manual backup right now.
async fn create_backup(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let session = match authorize_csrf(&headers, &state, PERM_BACKUP_MANAGE).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let data_dir = state.data_dir();
    let now = SystemTime::now();
    let paths = archive_paths(&state);
    match backup::backup_db_with(&state.db, &data_dir, BackupKind::Manual, now, &paths).await {
        Ok(path) => {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            tracing::info!(user = %session.username, path = %path.display(), "audit: manual backup written");
            let entry = match backup::find_backup(&data_dir, &name) {
                Some(file) => entry_json(&file),
                None => serde_json::json!({
                    "name": name,
                    "kind": BackupKind::Manual.as_str(),
                    "size": std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0),
                    "created_at": nastra_core::db::unix_seconds(now),
                }),
            };
            crate::router::json_with_status(StatusCode::CREATED, &entry)
        }
        Err(e) => db_error(e),
    }
}

/// `GET /api/v1/system/backups/{name}/download` — the archive itself. The
/// name has to be an existing managed backup; anything else is a 404, so the
/// route can never be used to read a file outside the backup directories.
async fn download_backup(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    if let Err(resp) = authorize(&headers, &state, PERM_BACKUP_READ).await {
        return resp;
    }
    let Some(file) = backup::find_backup(&state.data_dir(), &name) else {
        return err(
            StatusCode::NOT_FOUND,
            ErrorCode::NotFound,
            format!("backup {name} not found"),
        );
    };
    match tokio::fs::read(&file.path).await {
        Ok(bytes) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "application/zstd".to_string()),
                (
                    header::CONTENT_DISPOSITION,
                    format!("attachment; filename=\"{}\"", header_safe(&file.name)),
                ),
            ],
            bytes,
        )
            .into_response(),
        Err(e) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            ErrorCode::Internal,
            format!("cannot read backup: {e}"),
        ),
    }
}

/// `DELETE /api/v1/system/backups/{name}` — delete one managed backup.
async fn delete_backup(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    let session = match authorize_csrf(&headers, &state, PERM_BACKUP_MANAGE).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let Some(file) = backup::find_backup(&state.data_dir(), &name) else {
        return err(
            StatusCode::NOT_FOUND,
            ErrorCode::NotFound,
            format!("backup {name} not found"),
        );
    };
    match tokio::fs::remove_file(&file.path).await {
        Ok(()) => {
            tracing::info!(user = %session.username, name = %file.name, "audit: backup deleted");
            Json(serde_json::json!({ "ok": true })).into_response()
        }
        Err(e) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            ErrorCode::Internal,
            format!("cannot delete backup: {e}"),
        ),
    }
}

/// Header-safe form of a backup file name: only the characters real archive
/// names use survive, so nothing can break out of the quoted filename.
fn header_safe(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_safe_strips_quotes_and_separators() {
        assert_eq!(
            header_safe("nastra-daily-1700000000.tar.zst"),
            "nastra-daily-1700000000.tar.zst"
        );
        assert_eq!(
            header_safe("bad\"; filename=\"x\".tar.zst"),
            "badfilenamex.tar.zst"
        );
        assert_eq!(header_safe("../../etc/passwd"), "....etcpasswd");
    }
}
