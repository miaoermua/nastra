//! Format routes (`docs/api.md` "格式化").
//!
//! - `GET  /api/v1/storage/format/status` — backend status (`ready` /
//!   `unmanaged`)
//! - `POST /api/v1/storage/format/plan`   — plan formatting a device
//! - `POST /api/v1/storage/format/apply`  — format it as a job
//!
//! Design decisions (recorded in docs/api.md and docs/design.md):
//!
//! - Formatting is destructive and **admin-only** (`storage.disks.write`);
//!   the plan/apply writes are guarded by CSRF, and the operation requires a
//!   **second confirmation**: the caller must echo the device name as the
//!   `confirm` token (the user types the device name before a destructive
//!   action). The status GET is a read and needs no CSRF.
//! - Formatting goes through `wipefs -a` then `mkfs.<fstype>` (util-linux,
//!   e2fsprogs, xfsprogs, btrfs-progs); Nastra never writes raw device images.
//! - **Read-only devices are refused** (kernel ro flag or write-protected
//!   USB), **USB devices get extra rules** (minimum size, not initializing),
//!   **sleeping disks are never woken** (`smartctl -n standby`), and the
//!   **system disk is refused**.
//! - Device identity (serial + size) is captured at plan time and re-checked
//!   at apply time, so a device that renumbered is not formatted.
//! - Plans are fingerprinted from the payload *and* the live state, so a
//!   state change in between makes the plan stale (`PLAN_STALE`).

use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use nastra_core::{PlanError, StoredPlan};
use nastra_platform::{
    DeviceIdentity, FormatRefusal, confirmation_matches, confirmation_token, format_refusals,
    is_allowed_format_type, mkfs_command_for, validate_device, validate_label,
};
use nastra_protocol::{DeviceFingerprint, ErrorCode, JobStatus, PlanStep};
use serde::Serialize;
use std::time::SystemTime;

use crate::err;
use crate::router::{PERM_STORAGE_WRITE, authorize, authorize_csrf, db_error};
use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/storage/format/status", get(get_format_status))
        .route("/api/v1/storage/format/plan", post(plan_format))
        .route("/api/v1/storage/format/apply", post(apply_format))
}

/// Backend status of the format feature.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct FormatStatus {
    /// `ready` (the host can format) or `unmanaged` (recorded state, not an
    /// error: the commands are missing or the process lacks privileges).
    pub status: &'static str,
    /// Whether this process holds root privileges.
    pub privileged: bool,
    /// Filesystem types the host can create.
    pub supported_types: Vec<String>,
    /// Short English reason, present for `unmanaged`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Evaluate the format backend: root privilege plus at least one mkfs.
pub(crate) async fn format_status(state: &AppState) -> FormatStatus {
    let host = state.format_host();
    let host2 = host.clone();
    let privileged = host_call(move || host.privileged()).await.unwrap_or(false);
    let supported = host_call(move || host2.supported_types())
        .await
        .unwrap_or_default();
    if !privileged {
        return FormatStatus {
            status: "unmanaged",
            privileged,
            supported_types: supported,
            reason: Some("nastra-web is not running as root".into()),
        };
    }
    if supported.is_empty() {
        return FormatStatus {
            status: "unmanaged",
            privileged,
            supported_types: supported,
            reason: Some("no mkfs command is available".into()),
        };
    }
    FormatStatus {
        status: "ready",
        privileged,
        supported_types: supported,
        reason: None,
    }
}

/// `GET /api/v1/storage/format/status` — always 200.
///
/// A read, so it uses the read authorization (session + `storage.disks.write`
/// role check, admin-only) without the CSRF header; CSRF is verified on the
/// state-changing plan/apply endpoints only (docs/api.md "格式化").
pub(crate) async fn get_format_status(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = authorize(&headers, &state, PERM_STORAGE_WRITE).await {
        return resp;
    }
    Json(format_status(&state).await).into_response()
}

// --- shared helpers --------------------------------------------------------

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

async fn host_call<T, F>(f: F) -> Result<T, Response>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    match tokio::task::spawn_blocking(f).await {
        Ok(value) => Ok(value),
        Err(e) => {
            tracing::warn!(error = %e, "format host call failed");
            Err(err(
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                "format host call failed",
            ))
        }
    }
}

async fn fail_job(state: &AppState, job_id: &str, message: &str) {
    let _ = state
        .finish_job(job_id, JobStatus::Failed, Some(message.to_string()))
        .await;
}

// --- request resolution ----------------------------------------------------

/// A format request resolved against the live host: everything the plan
/// fingerprint is computed from.
struct FormatRequest {
    device: String,
    fstype: String,
    label: Option<String>,
    identity: DeviceIdentity,
    refusals: Vec<FormatRefusal>,
}

impl FormatRequest {
    /// Fingerprint: device identity + fstype + label + live refusal state.
    /// A device that renumbered, got mounted, or went read-only in between
    /// produces a different fingerprint, making the plan stale.
    fn fingerprint(&self) -> String {
        let serial = self.identity.serial.as_deref().unwrap_or("-");
        let mounted = if self.identity.mounted {
            "mounted"
        } else {
            "unmounted"
        };
        let ro = match self.identity.read_only {
            Some(true) => "ro",
            Some(false) => "rw",
            None => "unknown",
        };
        let label = self.label.as_deref().unwrap_or("-");
        format!(
            "format:{}:{}:{}:{}:{}:{}:{}",
            self.device, self.identity.size_bytes, serial, self.fstype, label, mounted, ro
        )
    }
}

/// Validate the payload and resolve it against the host: device exists,
/// type is allowed, confirmation matches, refusals evaluated.
async fn resolve_format_request(
    state: &AppState,
    device: &str,
    fstype: &str,
    label: Option<&str>,
    confirm: &str,
) -> Result<FormatRequest, Response> {
    validate_device(device).map_err(invalid)?;
    if !is_allowed_format_type(fstype) {
        return Err(invalid(format!(
            "unsupported filesystem type {fstype}; supported: {}",
            nastra_platform::ALLOWED_FORMAT_TYPES.join(", ")
        )));
    }
    if mkfs_command_for(fstype).is_none() {
        return Err(invalid(format!("no mkfs command for {fstype}")));
    }
    if let Some(label) = label {
        validate_label(label).map_err(invalid)?;
    }
    if !confirmation_matches(confirm, device) {
        return Err(invalid(format!(
            "confirm must be the device name ({})",
            confirmation_token(device)
        )));
    }
    let host = state.format_host();
    let device_owned = device.to_string();
    let inspected = match host_call(move || host.identity(&device_owned)).await {
        Ok(result) => result,
        Err(resp) => return Err(resp),
    };
    let identity = match inspected {
        Ok(found) => found,
        Err(reason) => {
            return Err(err(
                StatusCode::SERVICE_UNAVAILABLE,
                ErrorCode::Unsupported,
                reason,
            ));
        }
    };
    let Some(identity) = identity else {
        return Err(err(
            StatusCode::NOT_FOUND,
            ErrorCode::InvalidRequest,
            format!("device {device} not found"),
        ));
    };
    let power = {
        let host = state.format_host();
        let device_owned = device.to_string();
        host_call(move || host.power_state(&device_owned))
            .await
            .unwrap_or(nastra_platform::DiskPowerState::Unknown)
    };
    let root_source = {
        let host = state.format_host();
        host_call(move || host.root_source()).await.unwrap_or(None)
    };
    let refusals = format_refusals(&identity, power, root_source.as_deref());
    Ok(FormatRequest {
        device: device.to_string(),
        fstype: fstype.to_string(),
        label: label.map(str::to_string),
        identity,
        refusals,
    })
}

/// Map refusals onto an error response. The first refusal wins; the message
/// is the short English reason.
fn refusal_response(refusals: &[FormatRefusal]) -> Option<Response> {
    refusals.first().map(|refusal| conflict(refusal.reason()))
}

#[derive(Debug, serde::Deserialize)]
pub(crate) struct FormatPlanBody {
    device: String,
    fstype: String,
    #[serde(default)]
    label: Option<String>,
    /// Second confirmation: must equal the device name (e.g. `sdb1`).
    confirm: String,
}

/// `POST /api/v1/storage/format/plan`
pub(crate) async fn plan_format(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<FormatPlanBody>, JsonRejection>,
) -> Response {
    let session = match authorize_csrf(&headers, &state, PERM_STORAGE_WRITE).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let Json(body) = match body {
        Ok(body) => body,
        Err(rejection) => return json_rejection(rejection),
    };
    let status = format_status(&state).await;
    if status.status != "ready" {
        let reason = status
            .reason
            .unwrap_or_else(|| "format backend is not available".to_string());
        return err(StatusCode::CONFLICT, ErrorCode::Unsupported, reason);
    }
    if !status.supported_types.contains(&body.fstype) {
        return invalid(format!(
            "filesystem type {} is not supported on this host; supported: {}",
            body.fstype,
            status.supported_types.join(", ")
        ));
    }
    let request = match resolve_format_request(
        &state,
        &body.device,
        &body.fstype,
        body.label.as_deref(),
        &body.confirm,
    )
    .await
    {
        Ok(request) => request,
        Err(resp) => return resp,
    };
    if let Some(resp) = refusal_response(&request.refusals) {
        return resp;
    }
    let mut steps = Vec::new();
    steps.push(PlanStep {
        description: format!("wipe existing signatures from {}", request.device),
        operation: "wipefs".into(),
    });
    let label_suffix = request
        .label
        .as_deref()
        .map(|l| format!(" with label {l}"))
        .unwrap_or_default();
    steps.push(PlanStep {
        description: format!(
            "create a {} filesystem on {}{}",
            request.fstype, request.device, label_suffix
        ),
        operation: "mkfs".into(),
    });
    let impact = format!(
        "all data on {} will be destroyed and cannot be recovered; the device will be reformatted as {}",
        request.device, request.fstype
    );
    let fingerprint = request.fingerprint();
    let plan = StoredPlan::new(
        "storage.format",
        request.device.clone(),
        steps,
        impact,
        fingerprint.clone(),
        SystemTime::now(),
    );
    let plan = state.plans.lock().unwrap().create(plan);
    tracing::info!(
        user = %session.username,
        device = %request.device,
        fstype = %request.fstype,
        plan = %plan.id,
        "audit: format plan created"
    );
    Json(serde_json::json!({
        "plan_id": plan.id,
        "expires_at": plan.expires_at,
        "action": plan.action,
        "device": request.device,
        "fstype": request.fstype,
        "label": request.label,
        "steps": plan.steps,
        "impact": plan.impact,
        "fingerprint": fingerprint,
    }))
    .into_response()
}

#[derive(Debug, serde::Deserialize)]
pub(crate) struct FormatApplyBody {
    plan_id: String,
    device: String,
    fstype: String,
    #[serde(default)]
    label: Option<String>,
    /// Second confirmation: must equal the device name.
    confirm: String,
}

/// `POST /api/v1/storage/format/apply`
pub(crate) async fn apply_format(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<FormatApplyBody>, JsonRejection>,
) -> Response {
    let session = match authorize_csrf(&headers, &state, PERM_STORAGE_WRITE).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let Json(body) = match body {
        Ok(body) => body,
        Err(rejection) => return json_rejection(rejection),
    };
    let status = format_status(&state).await;
    if status.status != "ready" {
        let reason = status
            .reason
            .unwrap_or_else(|| "format backend is not available".to_string());
        return err(StatusCode::CONFLICT, ErrorCode::Unsupported, reason);
    }
    let request = match resolve_format_request(
        &state,
        &body.device,
        &body.fstype,
        body.label.as_deref(),
        &body.confirm,
    )
    .await
    {
        Ok(request) => request,
        Err(resp) => return resp,
    };
    // Refusals are re-checked before the plan is consumed, so a refused
    // request does not eat the plan.
    if let Some(resp) = refusal_response(&request.refusals) {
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
    if existing.action != "storage.format" {
        return invalid(format!(
            "plan is a {} plan, not a storage.format plan",
            existing.action
        ));
    }
    if existing.target != request.device {
        return invalid(format!(
            "plan targets {}, not {}",
            existing.target, request.device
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
                "plan expired or the device state changed",
            ),
        };
    }
    let job = match state.create_job("storage.format", &request.device).await {
        Ok(job) => job,
        Err(e) => return db_error(e),
    };
    let host = state.format_host();
    let (device, fstype, label) = (
        request.device.clone(),
        request.fstype.clone(),
        request.label.clone(),
    );
    // Device identity fingerprint: the agent re-verifies it independently
    // before wiping, so a device that renumbered between plan and apply is
    // never formatted. The serial is advisory (the agent only compares it
    // when the device still reports one).
    let fingerprint = DeviceFingerprint {
        name: request.identity.name.clone(),
        size_bytes: request.identity.size_bytes,
        serial: request.identity.serial.clone(),
    };
    let formatted =
        match host_call(move || host.format(&device, &fstype, label.as_deref(), Some(&fingerprint)))
            .await
    {
        Ok(result) => result,
        Err(resp) => {
            fail_job(&state, &job.id, "format host call failed").await;
            return resp;
        }
    };
    if let Err(reason) = formatted {
        fail_job(&state, &job.id, &reason).await;
        tracing::info!(
            user = %session.username,
            device = %request.device,
            fstype = %request.fstype,
            job = %job.id,
            error = %reason,
            "audit: format apply failed"
        );
        return gateway("format failed");
    }
    if let Err(e) = state.finish_job(&job.id, JobStatus::Succeeded, None).await {
        return db_error(e);
    }
    tracing::info!(
        user = %session.username,
        device = %request.device,
        fstype = %request.fstype,
        job = %job.id,
        "audit: format apply finished"
    );
    Json(serde_json::json!({
        "ok": true,
        "job_id": job.id,
        "device": request.device,
        "fstype": request.fstype,
        "formatted": true,
    }))
    .into_response()
}
