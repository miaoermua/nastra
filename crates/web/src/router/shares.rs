//! Shares module routes (`docs/api.md` "共享").
//!
//! - `GET  /api/v1/shares` — SMB/NFS protocol status
//! - `POST /api/v1/shares/{protocol}/plan`  — plan enabling/disabling a protocol
//! - `POST /api/v1/shares/{protocol}/apply` — apply a plan to the systemd units
//!
//! Design decisions (recorded in docs/api.md and docs/modules.md):
//!
//! - Protocols are managed only by toggling their systemd units; Nastra
//!   never installs packages and never edits `smb.conf` or `/etc/exports`.
//! - A backend that is not installed (capability probe unavailable) is
//!   reported as status `"unmanaged"` — a recorded state, never an error.
//!   The status endpoint answers 200 with the distro package hints; the
//!   plan endpoint refuses with 409 `UNSUPPORTED`.
//! - Asking for the state a protocol is already in is refused with 409
//!   `INVALID_REQUEST` so the confirmation dialog always describes a real
//!   change.
//! - Plans are fingerprinted from the live protocol state, so a state
//!   change between plan and apply makes the plan stale (`PLAN_STALE`).

use crate::agent_client::UnitOp;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use nastra_core::StoredPlan;
use nastra_platform::ShareProtocol;
use nastra_protocol::{ErrorCode, Event, JobStatus, PlanStep};
use serde::Serialize;
use std::time::SystemTime;

use crate::err;
use crate::router::{PERM_SHARES_READ, PERM_SHARES_WRITE, authorize, authorize_csrf, db_error};
use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/shares", get(list_shares))
        .route("/api/v1/shares/{protocol}/plan", post(plan_share))
        .route("/api/v1/shares/{protocol}/apply", post(apply_share))
}

/// Status of one share protocol (`docs/api.md`).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ShareStatus {
    pub protocol: &'static str,
    /// `enabled` (unit active), `disabled` (installed, unit inactive) or
    /// `unmanaged` (backend not installed — recorded state, not an error).
    pub status: &'static str,
    /// Resolved systemd unit, present for `enabled`/`disabled`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service: Option<String>,
    /// Distro package hints, present for `unmanaged`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub packages: Option<Vec<String>>,
    /// Short English reason, present for `unmanaged`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Serialize)]
struct SharesBody {
    protocols: Vec<ShareStatus>,
}

/// Evaluate one protocol against the capability probe and systemd.
///
/// The probe decides whether the backend is installed (on development hosts
/// every capability is unavailable, so both protocols report `unmanaged`
/// with HTTP 200). When installed, the first candidate unit that exists in
/// systemd is the managed one; none existing is also `unmanaged`.
pub(crate) async fn share_status(state: &AppState, protocol: ShareProtocol) -> ShareStatus {
    let distro = crate::state::distro_key();
    let outcome = state.capabilities.probe(
        protocol.capability(),
        &distro,
        state.probe_evaluator().as_ref(),
    );
    if !outcome.available {
        let reason = format!(
            "{} is not installed",
            protocol
                .capability()
                .rsplit('.')
                .next()
                .unwrap_or(protocol.capability())
        );
        return ShareStatus {
            protocol: protocol.id(),
            status: "unmanaged",
            service: None,
            packages: Some(outcome.suggested_packages),
            reason: Some(reason),
        };
    }
    for unit in protocol.candidate_units() {
        if let Ok(unit_status) = state.systemd.get_unit(&state.units, unit).await {
            let status = if unit_status.active_state == "active" {
                "enabled"
            } else {
                "disabled"
            };
            return ShareStatus {
                protocol: protocol.id(),
                status,
                service: Some(unit.to_string()),
                packages: None,
                reason: None,
            };
        }
    }
    ShareStatus {
        protocol: protocol.id(),
        status: "unmanaged",
        service: None,
        packages: Some(outcome.suggested_packages),
        reason: Some(format!(
            "no candidate unit found (tried {})",
            protocol.candidate_units().join(", ")
        )),
    }
}

/// `GET /api/v1/shares`
pub(crate) async fn list_shares(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = authorize(&headers, &state, PERM_SHARES_READ).await {
        return resp;
    }
    let mut protocols = Vec::new();
    for protocol in ShareProtocol::ALL {
        protocols.push(share_status(&state, protocol).await);
    }
    Json(SharesBody { protocols }).into_response()
}

#[derive(Debug, serde::Deserialize)]
pub(crate) struct PlanBody {
    enabled: bool,
}

/// Map axum's JSON rejection (missing body, wrong shape) onto the shared
/// 400 `INVALID_REQUEST` error body instead of the default 422 text.
fn json_rejection(rejection: axum::extract::rejection::JsonRejection) -> Response {
    err(
        StatusCode::BAD_REQUEST,
        ErrorCode::InvalidRequest,
        rejection.body_text(),
    )
}

/// Fingerprint of the live protocol state; a change makes plans stale.
fn protocol_fingerprint(status: &ShareStatus) -> String {
    format!("{}:{}", status.protocol, status.status)
}

fn unsupported(status: &ShareStatus) -> Response {
    let mut message = status
        .reason
        .clone()
        .unwrap_or_else(|| "backend is not installed".to_string());
    if let Some(packages) = &status.packages
        && !packages.is_empty()
    {
        message.push_str(&format!("; install one of: {}", packages.join(", ")));
    }
    err(StatusCode::CONFLICT, ErrorCode::Unsupported, message)
}

/// `POST /api/v1/shares/{protocol}/plan`
pub(crate) async fn plan_share(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(protocol_id): Path<String>,
    body: Result<Json<PlanBody>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let session = match authorize_csrf(&headers, &state, PERM_SHARES_WRITE).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let Json(body) = match body {
        Ok(body) => body,
        Err(rejection) => return json_rejection(rejection),
    };
    let Some(protocol) = ShareProtocol::from_id(&protocol_id) else {
        return err(
            StatusCode::NOT_FOUND,
            ErrorCode::ServiceNotFound,
            format!("share protocol {protocol_id} not found"),
        );
    };
    let status = share_status(&state, protocol).await;
    if status.status == "unmanaged" {
        return unsupported(&status);
    }
    // Refuse no-op plans: the confirmation dialog must describe a change.
    if (status.status == "enabled") == body.enabled {
        let label = protocol.label();
        let wanted = if body.enabled { "enabled" } else { "disabled" };
        return err(
            StatusCode::CONFLICT,
            ErrorCode::InvalidRequest,
            format!("{label} is already {wanted}"),
        );
    }
    let unit = status.service.clone().unwrap_or_default();
    let (steps, impact) = if body.enabled {
        (
            vec![
                PlanStep {
                    description: format!("enable {unit} at boot"),
                    operation: format!("enable {unit}"),
                },
                PlanStep {
                    description: format!("start {unit}"),
                    operation: format!("start {unit}"),
                },
            ],
            format!(
                "{} file sharing will be started and enabled at boot",
                protocol.label()
            ),
        )
    } else {
        (
            vec![
                PlanStep {
                    description: format!("stop {unit}"),
                    operation: format!("stop {unit}"),
                },
                PlanStep {
                    description: format!("disable {unit} at boot"),
                    operation: format!("disable {unit}"),
                },
            ],
            format!(
                "{} file sharing will be stopped and disabled at boot",
                protocol.label()
            ),
        )
    };
    let plan = StoredPlan::new(
        "shares",
        protocol.id(),
        steps,
        impact,
        protocol_fingerprint(&status),
        SystemTime::now(),
    );
    let plan = state.plans.lock().unwrap().create(plan);
    tracing::info!(
        user = %session.username,
        protocol = protocol.id(),
        enabled = body.enabled,
        plan = %plan.id,
        "audit: share plan created"
    );
    Json(serde_json::json!({
        "plan_id": plan.id,
        "expires_at": plan.expires_at,
        "steps": plan.steps,
        "impact": plan.impact,
    }))
    .into_response()
}

#[derive(Debug, serde::Deserialize)]
pub(crate) struct ApplyBody {
    plan_id: String,
}

/// `POST /api/v1/shares/{protocol}/apply`
pub(crate) async fn apply_share(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(protocol_id): Path<String>,
    Json(body): Json<ApplyBody>,
) -> Response {
    let session = match authorize_csrf(&headers, &state, PERM_SHARES_WRITE).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let Some(protocol) = ShareProtocol::from_id(&protocol_id) else {
        return err(
            StatusCode::NOT_FOUND,
            ErrorCode::ServiceNotFound,
            format!("share protocol {protocol_id} not found"),
        );
    };
    let status = share_status(&state, protocol).await;
    if status.status == "unmanaged" {
        return unsupported(&status);
    }
    let fingerprint = protocol_fingerprint(&status);
    // A plan that exists but belongs to another protocol is a bad request,
    // not a stale/conflict case; unknown plans are 404.
    let existing = state.plans.lock().unwrap().get(&body.plan_id).cloned();
    let Some(existing) = existing else {
        return err(
            StatusCode::NOT_FOUND,
            ErrorCode::InvalidRequest,
            "plan not found",
        );
    };
    if existing.target != protocol.id() {
        return err(
            StatusCode::BAD_REQUEST,
            ErrorCode::InvalidRequest,
            format!(
                "plan belongs to protocol {}, not {}",
                existing.target,
                protocol.id()
            ),
        );
    }
    let plan = state
        .plans
        .lock()
        .unwrap()
        .take(&body.plan_id, &fingerprint, SystemTime::now());
    let plan = match plan {
        Ok(plan) => plan,
        Err(nastra_core::PlanError::NotFound) => {
            return err(
                StatusCode::NOT_FOUND,
                ErrorCode::InvalidRequest,
                "plan not found",
            );
        }
        Err(nastra_core::PlanError::Stale | nastra_core::PlanError::Expired) => {
            return err(
                StatusCode::CONFLICT,
                ErrorCode::PlanStale,
                "plan expired or the protocol state changed",
            );
        }
    };
    let enable = plan
        .steps
        .iter()
        .any(|step| step.operation.starts_with("enable "));
    let unit = status.service.clone().unwrap_or_default();
    let job = match state
        .create_job(
            if enable {
                "shares.enable"
            } else {
                "shares.disable"
            },
            protocol.id(),
        )
        .await
    {
        Ok(job) => job,
        Err(e) => return db_error(e),
    };
    let ops: [(UnitOp, &str); 2] = if enable {
        [(UnitOp::Enable, "enable"), (UnitOp::Start, "start")]
    } else {
        [(UnitOp::Stop, "stop"), (UnitOp::Disable, "disable")]
    };
    let mut failure = None;
    for (op, _name) in ops {
        if let Err(e) = state.systemd.apply(&state.units, op, &unit).await {
            failure = Some(e);
            break;
        }
    }
    match failure {
        None => {
            if let Err(e) = state.finish_job(&job.id, JobStatus::Succeeded, None).await {
                return db_error(e);
            }
            let refreshed = share_status(&state, protocol).await;
            state.emit_event(Event::UnitChanged {
                name: unit.clone(),
                active_state: if enable {
                    "active".into()
                } else {
                    "inactive".into()
                },
                sub_state: if enable {
                    "running".into()
                } else {
                    "dead".into()
                },
            });
            tracing::info!(
                user = %session.username,
                protocol = protocol.id(),
                unit = %unit,
                job = %job.id,
                "audit: share apply finished"
            );
            Json(serde_json::json!({
                "ok": true,
                "job_id": job.id,
                "protocol": refreshed,
            }))
            .into_response()
        }
        Some(e) => {
            let message = e.to_string();
            let _ = state
                .finish_job(&job.id, JobStatus::Failed, Some(message.clone()))
                .await;
            tracing::info!(
                user = %session.username,
                protocol = protocol.id(),
                unit = %unit,
                job = %job.id,
                error = %message,
                "audit: share apply failed"
            );
            match e.code {
                ErrorCode::ServiceNotFound => err(
                    StatusCode::NOT_FOUND,
                    ErrorCode::ServiceNotFound,
                    format!("service {unit} not found"),
                ),
                ErrorCode::Unsupported => err(
                    StatusCode::SERVICE_UNAVAILABLE,
                    ErrorCode::Unsupported,
                    e.message,
                ),
                _ => {
                    tracing::warn!(error = %e.message, "agent unit operation failure");
                    err(
                        StatusCode::BAD_GATEWAY,
                        ErrorCode::Internal,
                        "systemd backend unavailable",
                    )
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::AppState;

    /// Unmanaged protocols carry package hints but no service field; managed
    /// ones carry the resolved unit but no hints. Serialized exactly once.
    #[tokio::test]
    async fn share_status_serializes_documented_shape() {
        let dir = tempfile::tempdir().unwrap();
        let db = nastra_core::db::Db::open(dir.path().join("nastra.db"))
            .await
            .unwrap();
        db.migrate().await.unwrap();
        let state = AppState::open_for_tests(db).await.unwrap();
        // Development host: every capability is unavailable.
        let status = share_status(&state, ShareProtocol::Smb).await;
        assert_eq!(status.status, "unmanaged");
        let value = serde_json::to_value(&status).unwrap();
        assert_eq!(value["protocol"], "smb");
        assert!(value["packages"].is_array());
        assert!(value["reason"].is_string());
        assert!(value.get("service").is_none(), "{value}");
    }

    #[test]
    fn unknown_protocol_ids_are_rejected() {
        assert!(ShareProtocol::from_id("ftp").is_none());
        assert_eq!(ShareProtocol::ALL, [ShareProtocol::Smb, ShareProtocol::Nfs]);
    }
}
