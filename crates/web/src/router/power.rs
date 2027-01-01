//! Power management routes (`docs/api.md` "电源管理"):
//!
//! - `GET|PUT /api/v1/system/cpupower` — CPU frequency scaling state and
//!   updates (governor, min/max frequency, energy performance preference,
//!   boost), backed by the kernel cpufreq sysfs interface.
//! - `GET|PUT /api/v1/storage/sleep` — disk standby policy (auto-sleep after
//!   idle minutes) plus per-disk power state probed without waking the disk.
//! - `POST /api/v1/storage/disks/{name}/sleep` — put one rotational disk into
//!   standby immediately.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use nastra_platform::{
    CpuPowerUpdate, DiskPowerState, PowerError, SystemRunner, apply_cpu_power, disk_power_status,
    list_physical_disks, read_cpu_power, sleep_disk,
};
use serde::{Deserialize, Serialize};
use std::path::Path as FsPath;

use crate::disk_sleep::{self, DiskSleepConfig};
use crate::err;
use crate::router::{
    PERM_POWER_MANAGE, PERM_POWER_READ, authorize, authorize_csrf, db_error, now_seconds,
};
use crate::state::AppState;
use nastra_protocol::ErrorCode;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/system/cpupower",
            get(get_cpupower).put(put_cpupower),
        )
        .route(
            "/api/v1/storage/sleep",
            get(get_disk_sleep).put(put_disk_sleep),
        )
        .route("/api/v1/storage/disks/{name}/sleep", post(sleep_disk_now))
}

// --- CPU power (cpufreq) ---------------------------------------------------

async fn get_cpupower(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = authorize(&headers, &state, PERM_POWER_READ).await {
        return resp;
    }
    match tokio::task::spawn_blocking(|| read_cpu_power(FsPath::new("/sys"))).await {
        Ok(info) => Json(info).into_response(),
        Err(error) => {
            tracing::warn!(%error, "cpupower read task failed");
            err(
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                "cannot read cpufreq state",
            )
        }
    }
}

async fn put_cpupower(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<serde_json::Value>,
) -> Response {
    let session = match authorize_csrf(&headers, &state, PERM_POWER_MANAGE).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let update: CpuPowerUpdate = match serde_json::from_value(body) {
        Ok(update) => update,
        Err(error) => {
            return err(
                StatusCode::BAD_REQUEST,
                ErrorCode::InvalidRequest,
                format!("invalid cpupower request: {error}"),
            );
        }
    };
    let result =
        tokio::task::spawn_blocking(move || apply_cpu_power(FsPath::new("/sys"), &update)).await;
    match result {
        Ok(Ok(info)) => {
            tracing::info!(user = %session.username, "audit: cpupower settings updated");
            Json(info).into_response()
        }
        Ok(Err(PowerError::Invalid(message))) => {
            err(StatusCode::BAD_REQUEST, ErrorCode::InvalidRequest, message)
        }
        Ok(Err(PowerError::Unavailable(message))) => err(
            StatusCode::SERVICE_UNAVAILABLE,
            ErrorCode::Unsupported,
            message,
        ),
        Ok(Err(PowerError::Failed(message))) => {
            err(StatusCode::BAD_GATEWAY, ErrorCode::Internal, message)
        }
        Err(error) => {
            tracing::warn!(%error, "cpupower apply task failed");
            err(
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                "cannot apply cpufreq settings",
            )
        }
    }
}

// --- disk standby ----------------------------------------------------------

#[derive(Debug, Serialize)]
struct DiskSleepDiskView {
    name: String,
    path: String,
    model: String,
    size_bytes: u64,
    rotational: bool,
    state: DiskPowerState,
    /// True when the disk can be put to standby (rotational and reachable).
    supported: bool,
}

#[derive(Debug, Serialize)]
struct DiskSleepView {
    enabled: bool,
    idle_minutes: u32,
    disks: Vec<DiskSleepDiskView>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DiskSleepBody {
    enabled: bool,
    idle_minutes: u32,
}

fn probe_disks_for_sleep() -> Vec<DiskSleepDiskView> {
    let runner = SystemRunner;
    list_physical_disks(FsPath::new("/sys"))
        .into_iter()
        .map(|disk| {
            let device = FsPath::new("/dev").join(&disk.name);
            let (state, supported) = if disk.rotational && device.exists() {
                let status = disk_power_status(&runner, device.to_string_lossy().as_ref());
                (status.state, status.supported)
            } else {
                (DiskPowerState::Unknown, false)
            };
            DiskSleepDiskView {
                name: disk.name,
                path: disk.path,
                model: disk.model,
                size_bytes: disk.size_bytes,
                rotational: disk.rotational,
                state,
                supported: supported && disk.rotational,
            }
        })
        .collect()
}

async fn disk_sleep_view(state: &AppState) -> Result<DiskSleepView, Response> {
    let config = {
        let runtime = state
            .disk_sleep
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        runtime.config.clone()
    };
    match tokio::task::spawn_blocking(probe_disks_for_sleep).await {
        Ok(disks) => Ok(DiskSleepView {
            enabled: config.enabled,
            idle_minutes: config.idle_minutes,
            disks,
        }),
        Err(error) => {
            tracing::warn!(%error, "disk sleep probe task failed");
            Err(err(
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                "cannot probe disk power state",
            ))
        }
    }
}

async fn get_disk_sleep(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = authorize(&headers, &state, PERM_POWER_READ).await {
        return resp;
    }
    match disk_sleep_view(&state).await {
        Ok(view) => Json(view).into_response(),
        Err(resp) => resp,
    }
}

async fn put_disk_sleep(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<serde_json::Value>,
) -> Response {
    let session = match authorize_csrf(&headers, &state, PERM_POWER_MANAGE).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let parsed: DiskSleepBody = match serde_json::from_value(body) {
        Ok(body) => body,
        Err(error) => {
            return err(
                StatusCode::BAD_REQUEST,
                ErrorCode::InvalidRequest,
                format!("invalid disk sleep policy: {error}"),
            );
        }
    };
    let config = DiskSleepConfig {
        enabled: parsed.enabled,
        idle_minutes: parsed.idle_minutes,
    };
    if let Err(message) = config.validate() {
        return err(StatusCode::BAD_REQUEST, ErrorCode::InvalidRequest, message);
    }
    if let Err(error) = disk_sleep::save_config(&state.db, &config).await {
        return db_error(error);
    }
    {
        let mut runtime = state
            .disk_sleep
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        runtime.config = config.clone();
        runtime.revision = runtime.revision.wrapping_add(1);
    }
    tracing::info!(
        user = %session.username,
        enabled = config.enabled,
        idle_minutes = config.idle_minutes,
        "audit: disk sleep policy updated"
    );
    match disk_sleep_view(&state).await {
        Ok(view) => Json(view).into_response(),
        Err(resp) => resp,
    }
}

async fn sleep_disk_now(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    let session = match authorize_csrf(&headers, &state, PERM_POWER_MANAGE).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric()) {
        return err(
            StatusCode::BAD_REQUEST,
            ErrorCode::InvalidRequest,
            format!("invalid disk name {name:?}"),
        );
    }
    let lookup_name = name.clone();
    let probe = tokio::task::spawn_blocking(move || {
        let disk = list_physical_disks(FsPath::new("/sys"))
            .into_iter()
            .find(|disk| disk.name == lookup_name);
        let device = FsPath::new("/dev").join(&lookup_name);
        (disk, device.exists())
    })
    .await;
    let (disk, node_exists) = match probe {
        Ok(found) => found,
        Err(error) => {
            tracing::warn!(%error, "disk lookup task failed");
            return err(
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                "cannot probe disk",
            );
        }
    };
    let Some(disk) = disk else {
        return err(
            StatusCode::NOT_FOUND,
            ErrorCode::InvalidRequest,
            format!("disk {name} not found"),
        );
    };
    if !disk.rotational {
        return err(
            StatusCode::CONFLICT,
            ErrorCode::InvalidRequest,
            format!("disk {name} does not support standby (not rotational)"),
        );
    }
    if !node_exists {
        return err(
            StatusCode::SERVICE_UNAVAILABLE,
            ErrorCode::Unsupported,
            format!("device /dev/{name} is not available"),
        );
    }
    let device = format!("/dev/{name}");
    let result = tokio::task::spawn_blocking(move || sleep_disk(&SystemRunner, &device)).await;
    match result {
        Ok(Ok(())) => {
            tracing::info!(user = %session.username, disk = %name, "audit: disk put to standby");
            Json(serde_json::json!({
                "ok": true,
                "name": name,
                "state": "standby",
                "requested_at": now_seconds(),
            }))
            .into_response()
        }
        Ok(Err(message)) => err(StatusCode::BAD_GATEWAY, ErrorCode::Internal, message),
        Err(error) => {
            tracing::warn!(%error, "disk standby task failed");
            err(
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                "cannot put disk to standby",
            )
        }
    }
}
