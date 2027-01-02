//! Mount and unmount routes (`docs/api.md` "挂载与卸载").
//!
//! - `GET  /api/v1/storage/mount` — backend status (`ready` / `unmanaged`)
//! - `POST /api/v1/storage/mount/plan`   — plan mounting a device
//! - `POST /api/v1/storage/mount/apply`  — mount it as a job
//! - `POST /api/v1/storage/unmount/plan` — plan unmounting a mount point
//! - `POST /api/v1/storage/unmount/apply` — unmount it as a job
//!
//! Design decisions (recorded in docs/api.md and docs/modules.md):
//!
//! - Mounting goes through util-linux `mount`/`umount` and is verified with
//!   `findmnt`; Nastra never calls `mount(2)` itself and never edits
//!   `/etc/fstab`. Mounts are therefore **temporary**: gone after an unmount
//!   or a reboot.
//! - Mount points are `/mnt/<name>`, a single path component, derived from
//!   the device label or UUID unless the caller names one. The directory must
//!   be missing or empty — mounting over files would hide them.
//! - A backend that cannot mount (the `storage.mount` capability probe is
//!   unavailable, or the process is not root with `CAP_SYS_ADMIN`) is
//!   reported as status `"unmanaged"` — a recorded state, never an error.
//!   The status endpoint answers 200; plan and apply refuse with 409
//!   `UNSUPPORTED`.
//! - Plans are fingerprinted from the payload *and* the live state, so the
//!   apply request re-supplies the payload and a state change in between
//!   makes the plan stale (`PLAN_STALE`).

use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use nastra_core::{PlanError, StoredPlan};
use nastra_platform::{
    DirState, FilesystemInfo, default_mountpoint, normalize_mount_options, same_device,
    validate_device, validate_mountpoint,
};
use nastra_protocol::{ErrorCode, JobStatus, PlanStep};
use serde::Serialize;
use std::time::SystemTime;

use crate::err;
use crate::router::{PERM_STORAGE_READ, PERM_STORAGE_WRITE, authorize, authorize_csrf, db_error};
use crate::state::AppState;

/// Capability probed to decide whether the host can mount at all.
const MOUNT_CAPABILITY: &str = "storage.mount";

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/storage/mount", get(get_mount_status))
        .route("/api/v1/storage/mount/plan", post(plan_mount))
        .route("/api/v1/storage/mount/apply", post(apply_mount))
        .route("/api/v1/storage/unmount/plan", post(plan_unmount))
        .route("/api/v1/storage/unmount/apply", post(apply_unmount))
}

/// Backend status of the mount feature (`docs/api.md`).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct MountStatus {
    /// `ready` (the host can mount) or `unmanaged` (recorded state, not an
    /// error: the commands are missing or the process lacks privileges).
    pub status: &'static str,
    /// Whether this process holds root + `CAP_SYS_ADMIN`.
    pub privileged: bool,
    /// Distro package hints, present when the commands are missing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub packages: Option<Vec<String>>,
    /// Short English reason, present for `unmanaged`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Evaluate the mount backend: the `storage.mount` capability probe decides
/// whether the commands exist, the host decides whether we may use them.
pub(crate) async fn mount_status(state: &AppState) -> MountStatus {
    let distro = crate::state::distro_key();
    let outcome =
        state
            .capabilities
            .probe(MOUNT_CAPABILITY, &distro, state.probe_evaluator().as_ref());
    let host = state.mount_host();
    let privileged = host_call(move || host.privileged()).await.unwrap_or(false);
    if !outcome.available {
        return MountStatus {
            status: "unmanaged",
            privileged,
            packages: Some(outcome.suggested_packages),
            reason: Some("mount command is not available".into()),
        };
    }
    if !privileged {
        return MountStatus {
            status: "unmanaged",
            privileged,
            packages: None,
            reason: Some("insufficient privileges: nastra-web is not running as root".into()),
        };
    }
    MountStatus {
        status: "ready",
        privileged,
        packages: None,
        reason: None,
    }
}

/// `GET /api/v1/storage/mount` — always 200, never an error for `unmanaged`.
pub(crate) async fn get_mount_status(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = authorize(&headers, &state, PERM_STORAGE_READ).await {
        return resp;
    }
    Json(mount_status(&state).await).into_response()
}

// --- shared helpers --------------------------------------------------------

/// Map axum's JSON rejection (missing body, wrong shape) onto the shared 400
/// `INVALID_REQUEST` error body instead of the default 422 text.
fn json_rejection(rejection: JsonRejection) -> Response {
    err(
        StatusCode::BAD_REQUEST,
        ErrorCode::InvalidRequest,
        rejection.body_text(),
    )
}

fn invalid(message: impl Into<String>) -> Response {
    err(StatusCode::BAD_REQUEST, ErrorCode::InvalidRequest, message)
}

fn conflict(message: impl Into<String>) -> Response {
    err(StatusCode::CONFLICT, ErrorCode::InvalidRequest, message)
}

fn gateway(message: impl Into<String>) -> Response {
    err(StatusCode::BAD_GATEWAY, ErrorCode::Internal, message)
}

fn unsupported(status: &MountStatus) -> Response {
    let mut message = status
        .reason
        .clone()
        .unwrap_or_else(|| "mount backend is not available".to_string());
    if let Some(packages) = &status.packages
        && !packages.is_empty()
    {
        message.push_str(&format!("; install one of: {}", packages.join(", ")));
    }
    err(StatusCode::CONFLICT, ErrorCode::Unsupported, message)
}

/// Run one host call on the blocking pool. A panicking task becomes a 500
/// instead of poisoning the request.
async fn host_call<T, F>(f: F) -> Result<T, Response>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    match tokio::task::spawn_blocking(f).await {
        Ok(value) => Ok(value),
        Err(e) => {
            tracing::warn!(error = %e, "mount host call failed");
            Err(err(
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                "mount host call failed",
            ))
        }
    }
}

async fn fail_job(state: &AppState, job_id: &str, message: &str) {
    let _ = state
        .finish_job(job_id, JobStatus::Failed, Some(message.to_string()))
        .await;
}

// --- mount -----------------------------------------------------------------

/// A mount request resolved against the live host: everything the plan
/// fingerprint is computed from.
struct MountRequest {
    device: String,
    mountpoint: String,
    fstype: String,
    options: Vec<String>,
    /// Where `lsblk` says the device is mounted, if anywhere.
    device_mountpoint: Option<String>,
    /// What `findmnt` says is mounted at the mount point, if anything.
    mounted_here: Option<FilesystemInfo>,
    /// State of the mount point directory.
    dir_state: DirState,
}

impl MountRequest {
    /// Whether the device or the mount point already carries a filesystem;
    /// that is the part of the fingerprint a state change flips.
    fn already_mounted(&self) -> bool {
        self.device_mountpoint.is_some() || self.mounted_here.is_some()
    }

    fn fingerprint(&self) -> String {
        let token = if self.already_mounted() {
            "mounted"
        } else {
            "unmounted"
        };
        format!(
            "mount:{}:{}:{}:{}:{token}",
            self.device,
            self.fstype,
            self.mountpoint,
            self.options.join(",")
        )
    }
}

/// Validate the payload and resolve it against the host: device exists,
/// carries a filesystem, mount point derived or validated, live state read.
async fn resolve_mount_request(
    state: &AppState,
    device: &str,
    mountpoint: Option<&str>,
    options: Option<&[String]>,
) -> Result<MountRequest, Response> {
    validate_device(device).map_err(invalid)?;
    let options = normalize_mount_options(options.unwrap_or(&[])).map_err(invalid)?;
    if let Some(mountpoint) = mountpoint {
        validate_mountpoint(mountpoint).map_err(invalid)?;
    }
    let host = state.mount_host();
    let device_owned = device.to_string();
    let inspected = match host_call(move || host.inspect_device(&device_owned)).await {
        Ok(result) => result,
        Err(resp) => return Err(resp),
    };
    let found = match inspected {
        Ok(found) => found,
        Err(reason) => {
            return Err(err(
                StatusCode::SERVICE_UNAVAILABLE,
                ErrorCode::Unsupported,
                reason,
            ));
        }
    };
    let Some(found) = found else {
        return Err(err(
            StatusCode::NOT_FOUND,
            ErrorCode::InvalidRequest,
            format!("device {device} not found"),
        ));
    };
    let mountpoint = match mountpoint {
        Some(mountpoint) => mountpoint.to_string(),
        None => default_mountpoint(&found),
    };
    let fstype = found.fstype.clone().unwrap_or_default();
    if fstype.is_empty() {
        return Err(conflict(format!("no filesystem detected on {device}")));
    }
    let host = state.mount_host();
    let mountpoint_owned = mountpoint.clone();
    let mounted_here = match host_call(move || host.mounted_at(&mountpoint_owned)).await {
        Ok(result) => result,
        Err(resp) => return Err(resp),
    };
    let mounted_here = match mounted_here {
        Ok(entry) => entry,
        Err(reason) => {
            return Err(err(
                StatusCode::SERVICE_UNAVAILABLE,
                ErrorCode::Unsupported,
                reason,
            ));
        }
    };
    let host = state.mount_host();
    let mountpoint_owned = mountpoint.clone();
    let dir_state = match host_call(move || host.dir_state(&mountpoint_owned)).await {
        Ok(dir_state) => dir_state,
        Err(resp) => return Err(resp),
    };
    Ok(MountRequest {
        device: device.to_string(),
        mountpoint,
        fstype,
        options,
        device_mountpoint: found.mountpoint,
        mounted_here,
        dir_state,
    })
}

/// A mount point directory that cannot receive a filesystem: mounting over
/// it would hide the entries already there.
fn unusable_mountpoint(request: &MountRequest) -> Option<Response> {
    match request.dir_state {
        DirState::NotADirectory => Some(conflict(format!(
            "mount point {} exists and is not a directory",
            request.mountpoint
        ))),
        DirState::NonEmptyDir => Some(conflict(format!(
            "mount point {} is not empty",
            request.mountpoint
        ))),
        DirState::Missing | DirState::EmptyDir => None,
    }
}

#[derive(Debug, serde::Deserialize)]
pub(crate) struct MountPlanBody {
    device: String,
    #[serde(default)]
    mountpoint: Option<String>,
    #[serde(default)]
    options: Option<Vec<String>>,
}

/// `POST /api/v1/storage/mount/plan`
pub(crate) async fn plan_mount(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<MountPlanBody>, JsonRejection>,
) -> Response {
    let session = match authorize_csrf(&headers, &state, PERM_STORAGE_WRITE).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let Json(body) = match body {
        Ok(body) => body,
        Err(rejection) => return json_rejection(rejection),
    };
    let status = mount_status(&state).await;
    if status.status != "ready" {
        return unsupported(&status);
    }
    let request = match resolve_mount_request(
        &state,
        &body.device,
        body.mountpoint.as_deref(),
        body.options.as_deref(),
    )
    .await
    {
        Ok(request) => request,
        Err(resp) => return resp,
    };
    // Refuse no-op plans: the confirmation dialog must describe a change.
    if let Some(mounted) = &request.device_mountpoint {
        return conflict(format!(
            "device {} is already mounted at {mounted}",
            request.device
        ));
    }
    if request.mounted_here.is_some() {
        return conflict(format!(
            "mount point {} is already in use",
            request.mountpoint
        ));
    }
    if let Some(resp) = unusable_mountpoint(&request) {
        return resp;
    }
    let mut steps = Vec::new();
    if request.dir_state == DirState::Missing {
        steps.push(PlanStep {
            description: format!("create the mount point directory {}", request.mountpoint),
            operation: "mkdir".into(),
        });
    }
    steps.push(PlanStep {
        description: format!(
            "mount {} ({}, {}) at {}",
            request.device,
            request.fstype,
            request.options.join(","),
            request.mountpoint
        ),
        operation: "mount".into(),
    });
    let impact = format!(
        "{} will be mounted temporarily at {}: /etc/fstab is not modified, so the mount is gone after an unmount or a reboot",
        request.device, request.mountpoint
    );
    let fingerprint = request.fingerprint();
    let plan = StoredPlan::new(
        "storage.mount",
        request.mountpoint.clone(),
        steps,
        impact,
        fingerprint.clone(),
        SystemTime::now(),
    );
    let plan = state.plans.lock().unwrap().create(plan);
    tracing::info!(
        user = %session.username,
        device = %request.device,
        mountpoint = %request.mountpoint,
        fstype = %request.fstype,
        plan = %plan.id,
        "audit: mount plan created"
    );
    Json(serde_json::json!({
        "plan_id": plan.id,
        "expires_at": plan.expires_at,
        "action": plan.action,
        "device": request.device,
        "mountpoint": request.mountpoint,
        "fstype": request.fstype,
        "options": request.options,
        "steps": plan.steps,
        "impact": plan.impact,
        "fingerprint": fingerprint,
    }))
    .into_response()
}

#[derive(Debug, serde::Deserialize)]
pub(crate) struct MountApplyBody {
    plan_id: String,
    device: String,
    #[serde(default)]
    mountpoint: Option<String>,
    #[serde(default)]
    options: Option<Vec<String>>,
}

/// `POST /api/v1/storage/mount/apply`
pub(crate) async fn apply_mount(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<MountApplyBody>, JsonRejection>,
) -> Response {
    let session = match authorize_csrf(&headers, &state, PERM_STORAGE_WRITE).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let Json(body) = match body {
        Ok(body) => body,
        Err(rejection) => return json_rejection(rejection),
    };
    let status = mount_status(&state).await;
    if status.status != "ready" {
        return unsupported(&status);
    }
    // The payload is re-supplied and revalidated: the plan lives in the
    // fingerprint, not in a side table.
    let request = match resolve_mount_request(
        &state,
        &body.device,
        body.mountpoint.as_deref(),
        body.options.as_deref(),
    )
    .await
    {
        Ok(request) => request,
        Err(resp) => return resp,
    };
    // A mount point that cannot receive a filesystem is refused before the
    // plan is consumed, so a refused request does not eat the plan. An
    // already-mounted device is *not* refused here: the live state token in
    // the fingerprint turns that into PLAN_STALE.
    if let Some(resp) = unusable_mountpoint(&request) {
        return resp;
    }
    let fingerprint = request.fingerprint();
    let existing = state.plans.lock().unwrap().get(&body.plan_id).cloned();
    let Some(existing) = existing else {
        return err(
            StatusCode::NOT_FOUND,
            ErrorCode::InvalidRequest,
            "plan not found",
        );
    };
    if existing.action != "storage.mount" {
        return invalid(format!(
            "plan is a {} plan, not a storage.mount plan",
            existing.action
        ));
    }
    if existing.target != request.mountpoint {
        return invalid(format!(
            "plan targets {}, not {}",
            existing.target, request.mountpoint
        ));
    }
    let plan = state
        .plans
        .lock()
        .unwrap()
        .take(&body.plan_id, &fingerprint, SystemTime::now());
    if let Err(e) = plan {
        return match e {
            PlanError::NotFound => err(
                StatusCode::NOT_FOUND,
                ErrorCode::InvalidRequest,
                "plan not found",
            ),
            PlanError::Stale | PlanError::Expired => err(
                StatusCode::CONFLICT,
                ErrorCode::PlanStale,
                "plan expired or the resource state changed",
            ),
        };
    }
    let job = match state.create_job("storage.mount", &request.device).await {
        Ok(job) => job,
        Err(e) => return db_error(e),
    };
    // Prepare the mount point directory when it does not exist yet.
    let mut created_dir = false;
    if request.dir_state == DirState::Missing {
        let host = state.mount_host();
        let path = request.mountpoint.clone();
        let created = match host_call(move || host.create_dir(&path)).await {
            Ok(result) => result,
            Err(resp) => {
                fail_job(&state, &job.id, "mount host call failed").await;
                return resp;
            }
        };
        if let Err(reason) = created {
            tracing::warn!(error = %reason, "mount point directory could not be created");
            fail_job(&state, &job.id, &reason).await;
            tracing::info!(
                user = %session.username,
                device = %request.device,
                mountpoint = %request.mountpoint,
                job = %job.id,
                error = %reason,
                "audit: mount apply failed"
            );
            return gateway("mount failed");
        }
        created_dir = true;
    }
    let host = state.mount_host();
    let (device, mountpoint, fstype, options) = (
        request.device.clone(),
        request.mountpoint.clone(),
        request.fstype.clone(),
        request.options.clone(),
    );
    let mounted = match host_call(move || host.mount(&device, &mountpoint, &fstype, &options)).await
    {
        Ok(result) => result,
        Err(resp) => {
            fail_job(&state, &job.id, "mount host call failed").await;
            return resp;
        }
    };
    if let Err(reason) = mounted {
        // Best-effort cleanup: the directory we created is still empty.
        if created_dir {
            let host = state.mount_host();
            let path = request.mountpoint.clone();
            let _ = host_call(move || host.remove_dir(&path)).await;
        }
        fail_job(&state, &job.id, &reason).await;
        tracing::info!(
            user = %session.username,
            device = %request.device,
            mountpoint = %request.mountpoint,
            job = %job.id,
            error = %reason,
            "audit: mount apply failed"
        );
        return gateway("mount failed");
    }
    // The command reported success; findmnt is the authority.
    let host = state.mount_host();
    let mountpoint_owned = request.mountpoint.clone();
    let verified = match host_call(move || host.mounted_at(&mountpoint_owned)).await {
        Ok(Ok(Some(filesystem))) => same_device(&filesystem.device, &request.device),
        Ok(Ok(None)) => false,
        Ok(Err(reason)) => {
            tracing::warn!(error = %reason, "mount verification could not run");
            false
        }
        Err(_) => false,
    };
    if !verified {
        // Compensation: undo the mount we cannot see, then drop the
        // directory if we created it.
        let host = state.mount_host();
        let mountpoint_owned = request.mountpoint.clone();
        let device_owned = request.device.clone();
        let _ = host_call(move || host.umount(&mountpoint_owned, Some(&device_owned))).await;
        if created_dir {
            let host = state.mount_host();
            let path = request.mountpoint.clone();
            let _ = host_call(move || host.remove_dir(&path)).await;
        }
        fail_job(&state, &job.id, "mount verification failed").await;
        tracing::info!(
            user = %session.username,
            device = %request.device,
            mountpoint = %request.mountpoint,
            job = %job.id,
            "audit: mount verification failed"
        );
        return gateway("mount verification failed");
    }
    if let Err(e) = state.finish_job(&job.id, JobStatus::Succeeded, None).await {
        return db_error(e);
    }
    tracing::info!(
        user = %session.username,
        device = %request.device,
        mountpoint = %request.mountpoint,
        fstype = %request.fstype,
        job = %job.id,
        "audit: mount apply finished"
    );
    Json(serde_json::json!({
        "ok": true,
        "job_id": job.id,
        "device": request.device,
        "mountpoint": request.mountpoint,
        "fstype": request.fstype,
        "mounted": true,
    }))
    .into_response()
}

// --- unmount ---------------------------------------------------------------

/// Fingerprint of a mount point's live state; a change makes plans stale.
fn unmount_fingerprint(mountpoint: &str, device: &str, fstype: &str, state_token: &str) -> String {
    format!("unmount:{mountpoint}:{device}:{fstype}:{state_token}")
}

#[derive(Debug, serde::Deserialize)]
pub(crate) struct UnmountPlanBody {
    mountpoint: String,
}

/// `POST /api/v1/storage/unmount/plan`
pub(crate) async fn plan_unmount(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<UnmountPlanBody>, JsonRejection>,
) -> Response {
    let session = match authorize_csrf(&headers, &state, PERM_STORAGE_WRITE).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let Json(body) = match body {
        Ok(body) => body,
        Err(rejection) => return json_rejection(rejection),
    };
    let status = mount_status(&state).await;
    if status.status != "ready" {
        return unsupported(&status);
    }
    if let Err(reason) = validate_mountpoint(&body.mountpoint) {
        return invalid(reason);
    }
    let host = state.mount_host();
    let mountpoint_owned = body.mountpoint.clone();
    let mounted = match host_call(move || host.mounted_at(&mountpoint_owned)).await {
        Ok(result) => result,
        Err(resp) => return resp,
    };
    let mounted = match mounted {
        Ok(Some(filesystem)) => filesystem,
        Ok(None) => {
            return err(
                StatusCode::NOT_FOUND,
                ErrorCode::InvalidRequest,
                format!("mount point {} is not mounted", body.mountpoint),
            );
        }
        Err(reason) => {
            return err(
                StatusCode::SERVICE_UNAVAILABLE,
                ErrorCode::Unsupported,
                reason,
            );
        }
    };
    let steps = vec![
        PlanStep {
            description: format!(
                "unmount {} ({}, {})",
                body.mountpoint, mounted.device, mounted.fstype
            ),
            operation: "umount".into(),
        },
        PlanStep {
            description: format!(
                "verify with findmnt that {} is no longer mounted",
                body.mountpoint
            ),
            operation: "verify".into(),
        },
    ];
    let impact = format!(
        "{} will be unmounted: anything still using the filesystem keeps umount from succeeding, and /etc/fstab is not changed",
        body.mountpoint
    );
    let fingerprint = unmount_fingerprint(
        &body.mountpoint,
        &mounted.device,
        &mounted.fstype,
        "mounted",
    );
    let plan = StoredPlan::new(
        "storage.unmount",
        body.mountpoint.clone(),
        steps,
        impact,
        fingerprint.clone(),
        SystemTime::now(),
    );
    let plan = state.plans.lock().unwrap().create(plan);
    tracing::info!(
        user = %session.username,
        device = %mounted.device,
        mountpoint = %body.mountpoint,
        fstype = %mounted.fstype,
        plan = %plan.id,
        "audit: unmount plan created"
    );
    Json(serde_json::json!({
        "plan_id": plan.id,
        "expires_at": plan.expires_at,
        "action": plan.action,
        "device": mounted.device,
        "mountpoint": body.mountpoint,
        "fstype": mounted.fstype,
        "steps": plan.steps,
        "impact": plan.impact,
        "fingerprint": fingerprint,
    }))
    .into_response()
}

#[derive(Debug, serde::Deserialize)]
pub(crate) struct UnmountApplyBody {
    plan_id: String,
    mountpoint: String,
}

/// `POST /api/v1/storage/unmount/apply`
pub(crate) async fn apply_unmount(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<UnmountApplyBody>, JsonRejection>,
) -> Response {
    let session = match authorize_csrf(&headers, &state, PERM_STORAGE_WRITE).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let Json(body) = match body {
        Ok(body) => body,
        Err(rejection) => return json_rejection(rejection),
    };
    let status = mount_status(&state).await;
    if status.status != "ready" {
        return unsupported(&status);
    }
    if let Err(reason) = validate_mountpoint(&body.mountpoint) {
        return invalid(reason);
    }
    let host = state.mount_host();
    let mountpoint_owned = body.mountpoint.clone();
    let mounted = match host_call(move || host.mounted_at(&mountpoint_owned)).await {
        Ok(result) => result,
        Err(resp) => return resp,
    };
    // Nothing mounted any more: the fingerprint below cannot match the plan,
    // which is exactly the PLAN_STALE case.
    let (device, fstype, state_token) = match mounted {
        Ok(Some(filesystem)) => (filesystem.device, filesystem.fstype, "mounted"),
        Ok(None) => (String::new(), String::new(), "unmounted"),
        Err(reason) => {
            return err(
                StatusCode::SERVICE_UNAVAILABLE,
                ErrorCode::Unsupported,
                reason,
            );
        }
    };
    let fingerprint = unmount_fingerprint(&body.mountpoint, &device, &fstype, state_token);
    let existing = state.plans.lock().unwrap().get(&body.plan_id).cloned();
    let Some(existing) = existing else {
        return err(
            StatusCode::NOT_FOUND,
            ErrorCode::InvalidRequest,
            "plan not found",
        );
    };
    if existing.action != "storage.unmount" {
        return invalid(format!(
            "plan is a {} plan, not a storage.unmount plan",
            existing.action
        ));
    }
    if existing.target != body.mountpoint {
        return invalid(format!(
            "plan targets {}, not {}",
            existing.target, body.mountpoint
        ));
    }
    if let Err(e) = state
        .plans
        .lock()
        .unwrap()
        .take(&body.plan_id, &fingerprint, SystemTime::now())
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
                "plan expired or the resource state changed",
            ),
        };
    }
    let job = match state.create_job("storage.unmount", &body.mountpoint).await {
        Ok(job) => job,
        Err(e) => return db_error(e),
    };
    let host = state.mount_host();
    let mountpoint_owned = body.mountpoint.clone();
    // Bind the umount to the device the plan fingerprint captured. `device`
    // here comes from the live state and matched the plan fingerprint, so a
    // re-purposed mount point was already refused as PLAN_STALE.
    let device_owned = device.clone();
    let unmounted =
        match host_call(move || host.umount(&mountpoint_owned, Some(&device_owned))).await {
            Ok(result) => result,
            Err(resp) => {
                fail_job(&state, &job.id, "mount host call failed").await;
                return resp;
            }
        };
    if let Err(reason) = unmounted {
        fail_job(&state, &job.id, &reason).await;
        tracing::info!(
            user = %session.username,
            device = %device,
            mountpoint = %body.mountpoint,
            job = %job.id,
            error = %reason,
            "audit: unmount apply failed"
        );
        return gateway("unmount failed (the mount point may be busy)");
    }
    // The command reported success; findmnt is the authority.
    let host = state.mount_host();
    let mountpoint_owned = body.mountpoint.clone();
    let still_mounted = match host_call(move || host.mounted_at(&mountpoint_owned)).await {
        Ok(Ok(entry)) => entry.is_some(),
        Ok(Err(reason)) => {
            tracing::warn!(error = %reason, "unmount verification could not run");
            true
        }
        Err(_) => true,
    };
    if still_mounted {
        fail_job(&state, &job.id, "unmount verification failed").await;
        tracing::info!(
            user = %session.username,
            device = %device,
            mountpoint = %body.mountpoint,
            job = %job.id,
            "audit: unmount verification failed"
        );
        return gateway("unmount verification failed");
    }
    if let Err(e) = state.finish_job(&job.id, JobStatus::Succeeded, None).await {
        return db_error(e);
    }
    tracing::info!(
        user = %session.username,
        device = %device,
        mountpoint = %body.mountpoint,
        fstype = %fstype,
        job = %job.id,
        "audit: unmount apply finished"
    );
    Json(serde_json::json!({
        "ok": true,
        "job_id": job.id,
        "device": device,
        "mountpoint": body.mountpoint,
        "fstype": fstype,
        "mounted": false,
    }))
    .into_response()
}
