//! Services module routes (docs/api.md).
//!
//! - `GET  /api/v1/services` — systemd unit list
//! - `GET  /api/v1/services/{name}` — one unit
//! - `POST /api/v1/services/{name}/{start,stop,restart,enable,disable}` —
//!   returns `202 {job_id, status}`; the unit operation runs through the
//!   `nastra-agent` systemd backend (`zbus`) and the job records the outcome.
//!
//! On development hosts (non-Linux) the systemd bus does not exist; the
//! seeded unit list from `AppState` is used instead, mirroring the mock
//! backend `nastra-agent` itself falls back to off-target.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use nastra_agent::backend::{is_valid_unit_name, BackendError, UnitOp};
#[cfg(target_os = "linux")]
use nastra_agent::backend::{SystemdBackend, ZbusSystemdBackend};
use nastra_protocol::{ErrorCode, Event, LogEntry, ServiceUnit};

use crate::err;
use crate::router::notifications::{notify, NotificationLevel};
use crate::router::{
    authorize, authorize_csrf, db_error, require_module, PERM_SERVICES_MANAGE, PERM_SERVICES_READ,
};
use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/services", get(list_units))
        .route("/api/v1/services/{name}", get(unit_detail))
        .route("/api/v1/services/{name}/{action}", post(unit_action))
}

/// Accept both `ssh` and `ssh.service` in path parameters.
pub fn normalize_unit_name(name: &str) -> String {
    if name.contains('.') {
        name.to_string()
    } else {
        format!("{name}.service")
    }
}

fn backend_error(error: BackendError) -> Response {
    match error {
        BackendError::ServiceNotFound(name) => err(
            StatusCode::NOT_FOUND,
            ErrorCode::ServiceNotFound,
            format!("service {name} not found"),
        ),
        BackendError::InvalidUnitName(name) => err(
            StatusCode::BAD_REQUEST,
            ErrorCode::InvalidRequest,
            format!("invalid unit name: {name}"),
        ),
        BackendError::Unsupported(msg) => {
            err(StatusCode::SERVICE_UNAVAILABLE, ErrorCode::Unsupported, msg)
        }
        BackendError::Failed(msg) => {
            tracing::warn!(error = %msg, "systemd backend failure");
            err(
                StatusCode::BAD_GATEWAY,
                ErrorCode::Internal,
                "systemd backend unavailable",
            )
        }
    }
}

/// Read the unit list from systemd on Linux; development hosts use the
/// seeded list kept in [`AppState`].
#[cfg(target_os = "linux")]
async fn read_units(_state: &AppState) -> Result<Vec<ServiceUnit>, BackendError> {
    let backend = ZbusSystemdBackend::connect().await?;
    backend.list_units().await
}

#[cfg(not(target_os = "linux"))]
async fn read_units(state: &AppState) -> Result<Vec<ServiceUnit>, BackendError> {
    Ok(state.units.read().unwrap().clone())
}

#[cfg(target_os = "linux")]
async fn read_unit(_state: &AppState, name: &str) -> Result<ServiceUnit, BackendError> {
    let backend = ZbusSystemdBackend::connect().await?;
    backend.get_unit_status(name).await
}

#[cfg(not(target_os = "linux"))]
async fn read_unit(state: &AppState, name: &str) -> Result<ServiceUnit, BackendError> {
    state
        .units
        .read()
        .unwrap()
        .iter()
        .find(|unit| unit.name == name)
        .cloned()
        .ok_or_else(|| BackendError::ServiceNotFound(name.to_string()))
}

/// Apply one whitelisted unit operation. On Linux this goes through the
/// `zbus` systemd manager; development hosts have no systemd, so the
/// operation succeeds against the seeded unit list.
#[cfg(target_os = "linux")]
async fn apply_op(_state: &AppState, op: UnitOp, name: &str) -> Result<(), BackendError> {
    let backend = ZbusSystemdBackend::connect().await?;
    backend.apply(op, name).await
}

#[cfg(not(target_os = "linux"))]
async fn apply_op(_state: &AppState, _op: UnitOp, _name: &str) -> Result<(), BackendError> {
    Ok(())
}

/// `GET /api/v1/services`
pub(crate) async fn list_units(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = authorize(&headers, &state, PERM_SERVICES_READ).await {
        return resp;
    }
    if let Err(resp) = require_module(&state, "services") {
        return resp;
    }
    match read_units(&state).await {
        Ok(units) => Json(units).into_response(),
        Err(e) => backend_error(e),
    }
}

/// `GET /api/v1/services/{name}`
pub(crate) async fn unit_detail(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    if let Err(resp) = authorize(&headers, &state, PERM_SERVICES_READ).await {
        return resp;
    }
    if let Err(resp) = require_module(&state, "services") {
        return resp;
    }
    let name = normalize_unit_name(&name);
    if !is_valid_unit_name(&name) {
        return err(
            StatusCode::BAD_REQUEST,
            ErrorCode::InvalidRequest,
            format!("invalid unit name: {name}"),
        );
    }
    match read_unit(&state, &name).await {
        Ok(unit) => Json(unit).into_response(),
        Err(BackendError::ServiceNotFound(_)) => err(
            StatusCode::NOT_FOUND,
            ErrorCode::ServiceNotFound,
            format!("service {name} not found"),
        ),
        Err(e) => backend_error(e),
    }
}

/// Parse the action path segment into a whitelisted [`UnitOp`].
pub fn parse_action(action: &str) -> Option<UnitOp> {
    match action {
        "start" => Some(UnitOp::Start),
        "stop" => Some(UnitOp::Stop),
        "restart" => Some(UnitOp::Restart),
        "enable" => Some(UnitOp::Enable),
        "disable" => Some(UnitOp::Disable),
        _ => None,
    }
}

/// `POST /api/v1/services/{name}/{action}`
pub(crate) async fn unit_action(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((name, action)): Path<(String, String)>,
) -> Response {
    let session = match authorize_csrf(&headers, &state, PERM_SERVICES_MANAGE).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    if let Err(resp) = require_module(&state, "services") {
        return resp;
    }
    let Some(op) = parse_action(&action) else {
        return err(
            StatusCode::BAD_REQUEST,
            ErrorCode::InvalidRequest,
            format!("invalid unit action: {action}"),
        );
    };
    let unit = normalize_unit_name(&name);
    if !is_valid_unit_name(&unit) {
        return err(
            StatusCode::BAD_REQUEST,
            ErrorCode::InvalidRequest,
            format!("invalid unit name: {unit}"),
        );
    }
    // Refuse unknown units up front so the caller gets a 404 instead of a
    // job that can only fail.
    match read_unit(&state, &unit).await {
        Ok(_) => {}
        Err(BackendError::ServiceNotFound(_)) => {
            return err(
                StatusCode::NOT_FOUND,
                ErrorCode::ServiceNotFound,
                format!("service {unit} not found"),
            )
        }
        Err(e) => return backend_error(e),
    }

    let job = match state.create_job(&action, &unit).await {
        Ok(job) => job,
        Err(e) => return db_error(e),
    };
    state.emit_log(LogEntry {
        timestamp: job.created_at,
        unit: unit.clone(),
        priority: 6,
        message: format!("queued {action} via nastra-web"),
        cursor: format!("job={}", job.id),
    });
    // The 202 body reports the state the job was created in; the operation
    // itself is applied now and the outcome recorded on the job record (the
    // client polls GET /api/v1/jobs/{id}).
    let body = serde_json::json!({ "job_id": job.id, "status": job.status });
    let result = apply_op(&state, op, &unit).await;
    match result {
        Ok(()) => {
            if let Err(e) = state
                .finish_job(&job.id, nastra_protocol::JobStatus::Succeeded, None)
                .await
            {
                return db_error(e);
            }
            state.emit_event(Event::UnitChanged {
                name: unit.clone(),
                active_state: "active".into(),
                sub_state: "running".into(),
            });
            let level = NotificationLevel::Info;
            let _ = notify(
                &state,
                &session.username,
                level,
                "服务操作完成",
                &format!("{action} {unit} 已完成"),
                Some("/app/services"),
            )
            .await;
        }
        Err(e) => {
            let message = e.to_string();
            if let Err(db) = state
                .finish_job(
                    &job.id,
                    nastra_protocol::JobStatus::Failed,
                    Some(message.clone()),
                )
                .await
            {
                return db_error(db);
            }
            let _ = notify(
                &state,
                &session.username,
                NotificationLevel::Error,
                "服务操作失败",
                &format!("{action} {unit}: {message}"),
                Some("/app/services"),
            )
            .await;
        }
    }
    tracing::info!(
        user = %session.username,
        unit = %unit,
        action = %action,
        job = %job.id,
        "audit: unit action requested"
    );
    (StatusCode::ACCEPTED, Json(body)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_path_names_gain_the_service_suffix() {
        assert_eq!(normalize_unit_name("docker"), "docker.service");
        assert_eq!(normalize_unit_name("ssh.service"), "ssh.service");
        assert_eq!(
            normalize_unit_name("docker@default"),
            "docker@default.service"
        );
    }

    #[test]
    fn action_segment_is_whitelisted() {
        assert_eq!(parse_action("start"), Some(UnitOp::Start));
        assert_eq!(parse_action("disable"), Some(UnitOp::Disable));
        assert_eq!(parse_action("mask"), None);
        assert_eq!(parse_action("exec"), None);
    }
}
