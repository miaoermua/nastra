//! Power management routes (`docs/api.md` "电源管理" and "安全重启与关机"):
//!
//! - `GET|PUT /api/v1/system/cpupower` — CPU frequency scaling state and
//!   updates (governor, min/max frequency, energy performance preference,
//!   boost), backed by the kernel cpufreq sysfs interface.
//! - `GET|PUT /api/v1/storage/sleep` — disk standby policy (auto-sleep after
//!   idle minutes) plus per-disk power state probed without waking the disk.
//! - `POST /api/v1/storage/disks/{name}/sleep` — put one rotational disk into
//!   standby immediately.
//! - `GET  /api/v1/power/status` — reboot/shutdown capability (`ready` /
//!   `unmanaged`).
//! - `POST /api/v1/power/reboot/plan|apply`,
//!   `POST /api/v1/power/shutdown/plan|apply` — the safe reboot/shutdown
//!   flow: a plan-time safety checklist (sync tasks, temporary mounts,
//!   share clients, queued jobs, login sessions, `reboot-required`) whose
//!   snapshot goes into the fingerprint; apply re-checks it and refuses
//!   stale plans. Execution goes through logind over D-Bus, never a shell.
//!
//! Recorded decisions (docs/api.md): a running rsync task **hard-blocks**
//! the plan (no force option in v1); temporary `/mnt/*` mounts are listed
//! in the plan and force-unmounted during apply — a failed unmount aborts
//! the reboot.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use nastra_core::{PlanError, StoredPlan};
use nastra_platform::{
    CpuPowerInfo, CpuPowerUpdate, DiskPowerState, PowerProfile, RebootCapability, RebootChecklist,
    SystemRunner, disk_power_status, list_physical_disks, load_power_profile, read_cpu_power,
    save_power_profile,
};
use nastra_protocol::{ErrorCode, JobStatus, PlanStep};
use serde::{Deserialize, Serialize};
use std::path::Path as FsPath;
use std::time::SystemTime;

use crate::disk_sleep::{self, DiskSleepConfig};
use crate::err;
use crate::router::{
    PERM_POWER_MANAGE, PERM_POWER_READ, authorize, authorize_csrf, db_error, now_seconds,
};
use crate::state::{AppState, Session};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/system/cpupower",
            get(get_cpupower).put(put_cpupower),
        )
        .route(
            "/api/v1/system/power/profile",
            get(get_power_profile).put(put_power_profile),
        )
        .route(
            "/api/v1/storage/sleep",
            get(get_disk_sleep).put(put_disk_sleep),
        )
        .route("/api/v1/storage/disks/{name}/sleep", post(sleep_disk_now))
        .route("/api/v1/power/status", get(get_power_status))
        .route("/api/v1/power/reboot/plan", post(plan_reboot))
        .route("/api/v1/power/reboot/apply", post(apply_reboot))
        .route("/api/v1/power/shutdown/plan", post(plan_shutdown))
        .route("/api/v1/power/shutdown/apply", post(apply_shutdown))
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
    // B8: the cpufreq sysfs writes run inside nastra-agent; web never
    // touches /sys for this. The agent validates against hardware limits.
    let agent = state.agent.read().unwrap().clone();
    let result = tokio::task::spawn_blocking(move || {
        agent.apply_cpu_power(
            update.governor.as_deref(),
            update.min_freq_khz,
            update.max_freq_khz,
            update.energy_performance_preference.as_deref(),
            update.boost,
        )
    })
    .await;
    match result {
        Ok(Ok(())) => {
            tracing::info!(user = %session.username, "audit: cpupower settings updated");
            // Freshly read state for the response; reads stay local (read-only).
            match tokio::task::spawn_blocking(|| read_cpu_power(FsPath::new("/sys"))).await {
                Ok(info) => Json(info).into_response(),
                Err(_) => {
                    Json(serde_json::json!({ "available": false, "policies": [] })).into_response()
                }
            }
        }
        Ok(Err(message)) => agent_error(&message),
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

/// Map an agent-side refusal message onto an HTTP response. The agent reports
/// invalid input, unavailable hosts and write failures; without the typed
/// variant the message is classified conservatively as a backend failure.
fn agent_error(message: &str) -> Response {
    if message.contains("not available") || message.contains("not supported") {
        err(
            StatusCode::SERVICE_UNAVAILABLE,
            ErrorCode::Unsupported,
            message,
        )
    } else {
        err(StatusCode::BAD_GATEWAY, ErrorCode::Internal, message)
    }
}

/// GET /api/v1/system/power/profile — current power profile.
async fn get_power_profile(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = authorize(&headers, &state, PERM_POWER_READ).await {
        return resp;
    }
    match load_power_profile(&state.db).await {
        Ok(profile) => Json(serde_json::json!({
            "profile": profile.key(),
            "label": profile.label(),
        }))
        .into_response(),
        Err(e) => db_error(e),
    }
}

/// PUT /api/v1/system/power/profile — set power profile.
/// Body: { "profile": "performance" | "balanced" | "powersave" }
async fn put_power_profile(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<serde_json::Value>,
) -> Response {
    let session = match authorize_csrf(&headers, &state, PERM_POWER_MANAGE).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let profile_key = match body.get("profile").and_then(|v| v.as_str()) {
        Some(key) => key,
        None => {
            return err(
                StatusCode::BAD_REQUEST,
                ErrorCode::InvalidRequest,
                "missing 'profile' field",
            );
        }
    };
    let profile = match PowerProfile::from_key(profile_key) {
        Some(p) => p,
        None => {
            return err(
                StatusCode::BAD_REQUEST,
                ErrorCode::InvalidRequest,
                format!(
                    "invalid profile '{}'; allowed: performance, balanced, powersave",
                    profile_key
                ),
            );
        }
    };
    // Read current CPU info to apply the profile
    let info = match tokio::task::spawn_blocking(|| read_cpu_power(FsPath::new("/sys"))).await {
        Ok(info) => info,
        Err(e) => {
            tracing::warn!(%e, "cpupower read failed");
            return err(
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                "cannot read cpufreq state",
            );
        }
    };
    // B8: the profile becomes a CPU update and the sysfs writes run inside
    // nastra-agent; web never touches /sys for this.
    let update = profile.to_update(&info);
    let agent = state.agent.read().unwrap().clone();
    let result = tokio::task::spawn_blocking(move || {
        agent.apply_cpu_power(
            update.governor.as_deref(),
            update.min_freq_khz,
            update.max_freq_khz,
            update.energy_performance_preference.as_deref(),
            update.boost,
        )
    })
    .await;
    match result {
        Ok(Ok(())) => {
            if let Err(e) = save_power_profile(&state.db, profile).await {
                return db_error(e);
            }
            tracing::info!(user = %session.username, profile = %profile.key(), "audit: power profile updated");
            // Freshly read state for the response; reads stay local (read-only).
            let info =
                match tokio::task::spawn_blocking(|| read_cpu_power(FsPath::new("/sys"))).await {
                    Ok(info) => info,
                    Err(_) => CpuPowerInfo {
                        available: false,
                        scaling_driver: None,
                        boost: None,
                        policies: Vec::new(),
                    },
                };
            Json(serde_json::json!({
                "profile": profile.key(),
                "label": profile.label(),
                "cpupower": info,
            }))
            .into_response()
        }
        Ok(Err(message)) => agent_error(&message),
        Err(error) => {
            tracing::warn!(%error, "power profile apply task failed");
            err(
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                "cannot apply power profile",
            )
        }
    }
}

/// --- disk standby ----------------------------------------------------------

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
    // B9: web stays the configuration owner (database), but the watcher runs
    // inside nastra-agent. Push the policy to the agent and mirror it into
    // the local runtime copy so the view reflects it immediately; when the
    // agent refuses, the persisted setting is rolled back to the previous
    // value instead of diverging from what the agent executes.
    let previous = {
        let runtime = state
            .disk_sleep
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        runtime.config.clone()
    };
    let agent = state.agent.read().unwrap().clone();
    let push_agent = agent.clone();
    let push = tokio::task::spawn_blocking(move || {
        push_agent.set_disk_sleep(config.enabled, config.idle_minutes)
    })
    .await;
    if let Err(message) = push.map_err(|e| e.to_string()).and_then(|result| result) {
        tracing::warn!(%message, "disk sleep policy push to agent failed");
        return err(StatusCode::BAD_GATEWAY, ErrorCode::Internal, message);
    }
    {
        let mut runtime = state
            .disk_sleep
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        runtime.config = config.clone();
        runtime.revision = runtime.revision.wrapping_add(1);
    }
    if let Err(error) = disk_sleep::save_config(&state.db, &config).await {
        // Roll back the in-memory copy and the agent policy so the stored
        // setting never diverges from what the agent executes.
        {
            let mut runtime = state
                .disk_sleep
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            runtime.config = previous.clone();
            runtime.revision = runtime.revision.wrapping_add(1);
        }
        let rollback_agent = agent.clone();
        let rollback = previous.clone();
        let _ = tokio::task::spawn_blocking(move || {
            rollback_agent.set_disk_sleep(rollback.enabled, rollback.idle_minutes)
        })
        .await;
        return db_error(error);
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
    // B9: the standby command runs inside nastra-agent; web never calls
    // smartctl itself.
    let device = format!("/dev/{name}");
    let agent = state.agent.read().unwrap().clone();
    let result = tokio::task::spawn_blocking(move || agent.sleep_disk(&device)).await;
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

// --- safe reboot / shutdown -------------------------------------------------

/// Which power action a plan or apply handler drives.
#[derive(Debug, Clone, Copy)]
enum PowerKind {
    Reboot,
    Shutdown,
}

impl PowerKind {
    fn action(self) -> &'static str {
        match self {
            Self::Reboot => "power.reboot",
            Self::Shutdown => "power.shutdown",
        }
    }

    fn url(self) -> &'static str {
        match self {
            Self::Reboot => "reboot",
            Self::Shutdown => "shutdown",
        }
    }

    fn target_loaded(self, capability: &RebootCapability) -> bool {
        match self {
            Self::Reboot => capability.reboot_target_loaded,
            Self::Shutdown => capability.poweroff_target_loaded,
        }
    }

    fn unsupported_message(self) -> &'static str {
        match self {
            Self::Reboot => "reboot.target is not loaded or systemd-logind is not available",
            Self::Shutdown => "poweroff.target is not loaded or systemd-logind is not available",
        }
    }
}

/// `GET /api/v1/power/status` payload: the `ready`/`unmanaged` vocabulary
/// matches mounts and shares — `unmanaged` is a recorded state, never an
/// error, and GET always answers 200.
#[derive(Debug, Serialize)]
struct PowerStatus {
    status: &'static str,
    /// Whether a reboot is possible (reboot.target + logind).
    reboot: bool,
    /// Whether a shutdown is possible (poweroff.target + logind).
    shutdown: bool,
    /// `/run/reboot-required` marker exists (pending updates want a reboot).
    reboot_required: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

async fn power_status_view(state: &AppState) -> PowerStatus {
    let capability = state.power_host().capability().await;
    let reason = if !capability.logind_active {
        Some("systemd-logind is not available".to_string())
    } else if !capability.can_power() {
        Some("reboot/poweroff targets are not loaded".to_string())
    } else {
        None
    };
    PowerStatus {
        status: if reason.is_none() {
            "ready"
        } else {
            "unmanaged"
        },
        reboot: capability.can_reboot(),
        shutdown: capability.can_power_off(),
        reboot_required: capability.reboot_required,
        reason,
    }
}

async fn get_power_status(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = authorize(&headers, &state, PERM_POWER_READ).await {
        return resp;
    }
    Json(power_status_view(&state).await).into_response()
}

/// Fingerprint over the payload-independent live state: every checklist
/// item goes in, so any change between plan and apply is `PLAN_STALE`.
fn power_fingerprint(
    kind: PowerKind,
    capability: &RebootCapability,
    checklist: &RebootChecklist,
) -> String {
    format!(
        "{}:{reboot}:{poweroff}:{logind}:{marker}:{sync}:{mounts}:{clients}:{jobs}:{sessions}",
        kind.url(),
        reboot = capability.reboot_target_loaded,
        poweroff = capability.poweroff_target_loaded,
        logind = capability.logind_active,
        marker = capability.reboot_required,
        sync = checklist.sync_tasks.join(","),
        mounts = checklist.temp_mounts.join(","),
        clients = checklist.share_clients.join(","),
        jobs = checklist.pending_jobs.join(","),
        sessions = checklist.login_sessions.join(","),
    )
}

fn checklist_view(checklist: &RebootChecklist) -> serde_json::Value {
    serde_json::json!({
        "sync_tasks": checklist.sync_tasks,
        "temp_mounts": checklist.temp_mounts,
        "share_clients": checklist.share_clients,
        "pending_jobs": checklist.pending_jobs,
        "login_sessions": checklist.login_sessions,
        "reboot_required": checklist.reboot_required,
    })
}

async fn fail_job(state: &AppState, job_id: &str, message: &str) {
    let _ = state
        .finish_job(job_id, JobStatus::Failed, Some(message.to_string()))
        .await;
}

/// Plan a reboot or shutdown: capability gate, safety checklist, then a
/// fingerprinted plan. A running sync task hard-blocks (recorded decision:
/// no force option); temporary mounts become umount steps.
async fn power_plan(state: &AppState, session: &Session, kind: PowerKind) -> Response {
    let host = state.power_host();
    let capability = host.capability().await;
    if !kind.target_loaded(&capability) || !capability.logind_active {
        return err(
            StatusCode::CONFLICT,
            ErrorCode::Unsupported,
            kind.unsupported_message(),
        );
    }
    let checklist = host.checklist().await;
    // Recorded decision: rsync tasks in flight hard-block the plan, there
    // is no force flag in v1.
    if !checklist.sync_tasks.is_empty() {
        return err(
            StatusCode::CONFLICT,
            ErrorCode::InvalidRequest,
            format!(
                "sync tasks are running ({}); reboot/shutdown is blocked until they finish",
                checklist.sync_tasks.join(", ")
            ),
        );
    }
    let mut steps = Vec::new();
    // Recorded decision: temporary mounts are force-unmounted during apply;
    // a failed unmount aborts the power action.
    for mountpoint in &checklist.temp_mounts {
        steps.push(PlanStep {
            description: format!("unmount temporary mount {mountpoint}"),
            operation: "umount".into(),
        });
    }
    if !checklist.temp_mounts.is_empty() {
        steps.push(PlanStep {
            description: "verify every temporary mount is gone (aborts on failure)".into(),
            operation: "verify".into(),
        });
    }
    steps.push(PlanStep {
        description: format!(
            "ask logind to {} (Manager.{}(\"scheduled\"))",
            kind.url(),
            if matches!(kind, PowerKind::Reboot) {
                "Reboot"
            } else {
                "PowerOff"
            }
        ),
        operation: "power".into(),
    });
    let impact = format!(
        "the host will {} through systemd; logged-in sessions and share clients are dropped{}",
        kind.url(),
        if checklist.reboot_required {
            " (reboot-required: pending updates want a reboot)"
        } else {
            ""
        }
    );
    let fingerprint = power_fingerprint(kind, &capability, &checklist);
    let plan = StoredPlan::new(
        kind.action(),
        "host",
        steps,
        impact,
        fingerprint.clone(),
        SystemTime::now(),
    );
    let plan = state.plans.lock().unwrap().create(plan);
    tracing::info!(
        user = %session.username,
        action = kind.action(),
        sync_tasks = checklist.sync_tasks.len(),
        temp_mounts = checklist.temp_mounts.len(),
        plan = %plan.id,
        "audit: power plan created"
    );
    Json(serde_json::json!({
        "plan_id": plan.id,
        "expires_at": plan.expires_at,
        "action": plan.action,
        "target": plan.target,
        "steps": plan.steps,
        "impact": plan.impact,
        "checklist": checklist_view(&checklist),
        "fingerprint": fingerprint,
    }))
    .into_response()
}

async fn plan_reboot(
    State(state): State<AppState>,
    headers: HeaderMap,
    _body: Option<Json<serde_json::Value>>,
) -> Response {
    let session = match authorize_csrf(&headers, &state, PERM_POWER_MANAGE).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    power_plan(&state, &session, PowerKind::Reboot).await
}

async fn plan_shutdown(
    State(state): State<AppState>,
    headers: HeaderMap,
    _body: Option<Json<serde_json::Value>>,
) -> Response {
    let session = match authorize_csrf(&headers, &state, PERM_POWER_MANAGE).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    power_plan(&state, &session, PowerKind::Shutdown).await
}

#[derive(Debug, Deserialize)]
pub(crate) struct PowerApplyBody {
    plan_id: String,
}

/// Apply a reboot or shutdown: re-run the checklist, verify the fingerprint,
/// umount temporary mounts, then trigger logind. Any checklist change is
/// `PLAN_STALE`; a failed umount aborts before the power action runs.
async fn power_apply(
    state: &AppState,
    session: &Session,
    kind: PowerKind,
    plan_id: &str,
) -> Response {
    let host = state.power_host();
    let capability = host.capability().await;
    if !kind.target_loaded(&capability) || !capability.logind_active {
        return err(
            StatusCode::CONFLICT,
            ErrorCode::Unsupported,
            kind.unsupported_message(),
        );
    }
    let checklist = host.checklist().await;
    // The hard block fires before the plan is consumed: a refused request
    // does not eat the plan.
    if !checklist.sync_tasks.is_empty() {
        return err(
            StatusCode::CONFLICT,
            ErrorCode::InvalidRequest,
            format!(
                "sync tasks are running ({}); reboot/shutdown is blocked until they finish",
                checklist.sync_tasks.join(", ")
            ),
        );
    }
    let fingerprint = power_fingerprint(kind, &capability, &checklist);
    let existing = state.plans.lock().unwrap().get(plan_id).cloned();
    let Some(existing) = existing else {
        return err(
            StatusCode::NOT_FOUND,
            ErrorCode::InvalidRequest,
            "plan not found",
        );
    };
    if existing.action != kind.action() {
        return err(
            StatusCode::BAD_REQUEST,
            ErrorCode::InvalidRequest,
            format!(
                "plan is a {} plan, not a {} plan",
                existing.action,
                kind.action()
            ),
        );
    }
    if existing.target != "host" {
        return err(
            StatusCode::BAD_REQUEST,
            ErrorCode::InvalidRequest,
            format!("plan targets {}, not host", existing.target),
        );
    }
    if let Err(e) = state
        .plans
        .lock()
        .unwrap()
        .take(plan_id, &fingerprint, SystemTime::now())
    {
        return match e {
            PlanError::NotFound => err(
                StatusCode::NOT_FOUND,
                ErrorCode::InvalidRequest,
                "plan not found",
            ),
            PlanError::Stale | PlanError::Expired => err(
                StatusCode::CONFLICT,
                ErrorCode::PlanStale,
                "plan expired or the checklist state changed",
            ),
        };
    }
    let job = match state.create_job(kind.action(), "host").await {
        Ok(job) => job,
        Err(e) => return db_error(e),
    };
    // Recorded decision: unmount the temporary mounts first; any failure
    // aborts the power action (the job records the reason).
    let mut unmounted = Vec::new();
    for mountpoint in &checklist.temp_mounts {
        let host = state.power_host();
        let mountpoint = mountpoint.clone();
        // No plan device is recorded for temporary mounts; the agent unmounts
        // them plainly (still refusing submounts and non-Nastra-managed points).
        if let Err(reason) = host.umount(&mountpoint).await {
            tracing::warn!(
                error = %reason,
                mountpoint = %mountpoint,
                "temporary mount could not be unmounted; power action aborted"
            );
            fail_job(
                state,
                &job.id,
                &format!("unmount of {mountpoint} failed: {reason}"),
            )
            .await;
            tracing::info!(
                user = %session.username,
                action = kind.action(),
                job = %job.id,
                error = %reason,
                "audit: power apply aborted (unmount failed)"
            );
            return err(
                StatusCode::BAD_GATEWAY,
                ErrorCode::Internal,
                format!("unmount of {mountpoint} failed; {} aborted", kind.url()),
            );
        }
        unmounted.push(mountpoint);
    }
    let host = state.power_host();
    let result = match kind {
        PowerKind::Reboot => host.reboot().await,
        PowerKind::Shutdown => host.power_off().await,
    };
    if let Err(reason) = result {
        fail_job(state, &job.id, &reason).await;
        tracing::info!(
            user = %session.username,
            action = kind.action(),
            job = %job.id,
            error = %reason,
            "audit: power apply failed"
        );
        return err(
            StatusCode::BAD_GATEWAY,
            ErrorCode::Internal,
            format!("{} failed: {reason}", kind.url()),
        );
    }
    if let Err(e) = state.finish_job(&job.id, JobStatus::Succeeded, None).await {
        return db_error(e);
    }
    tracing::info!(
        user = %session.username,
        action = kind.action(),
        job = %job.id,
        unmounted = unmounted.len(),
        "audit: power apply scheduled"
    );
    Json(serde_json::json!({
        "ok": true,
        "job_id": job.id,
        "action": kind.action(),
        "scheduled": true,
        "unmounted": unmounted,
    }))
    .into_response()
}

async fn apply_reboot(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<PowerApplyBody>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let session = match authorize_csrf(&headers, &state, PERM_POWER_MANAGE).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let Json(body) = match body {
        Ok(body) => body,
        Err(rejection) => {
            return err(
                StatusCode::BAD_REQUEST,
                ErrorCode::InvalidRequest,
                rejection.body_text(),
            );
        }
    };
    power_apply(&state, &session, PowerKind::Reboot, &body.plan_id).await
}

async fn apply_shutdown(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<PowerApplyBody>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let session = match authorize_csrf(&headers, &state, PERM_POWER_MANAGE).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let Json(body) = match body {
        Ok(body) => body,
        Err(rejection) => {
            return err(
                StatusCode::BAD_REQUEST,
                ErrorCode::InvalidRequest,
                rejection.body_text(),
            );
        }
    };
    power_apply(&state, &session, PowerKind::Shutdown, &body.plan_id).await
}
