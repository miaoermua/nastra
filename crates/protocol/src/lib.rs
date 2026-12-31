//! Shared wire types for Nastra's HTTP API, SSE streams, and agent requests.
//!
//! All serialized types in this crate use `snake_case` field names and
//! `SCREAMING_SNAKE_CASE` error codes. Enums that appear in JSON use
//! `snake_case` variants; `AgentRequest` is the sole exception and uses
//! `#[serde(tag = "op", content = "args")]` with `PascalCase` variants as
//! documented in `docs/security.md`.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub mod plans;
pub use plans::PlanStatus;

/// Stable error codes clients switch on. Never parse `ApiError::message`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    /// Module is disabled or unavailable.
    ModuleDisabled,
    /// Module conditions are not met, so it cannot be enabled.
    ModuleUnavailable,
    /// Operation requires a two-step plan.
    PlanRequired,
    /// Plan expired or the resource fingerprint changed.
    PlanStale,
    /// Requested systemd unit was not found.
    ServiceNotFound,
    /// Authentication is required or failed.
    Unauthorized,
    /// Caller lacks permission for this operation.
    Forbidden,
    /// Request body or parameters are invalid.
    InvalidRequest,
    /// Internal server error.
    Internal,
    /// The capability or backend is not available on this host.
    Unsupported,
    /// Too many authentication attempts.
    RateLimited,
    /// Endpoint belongs to a later version (docs/api.md).
    NotImplemented,
    /// Path is outside the allowed directories, contains `..`, or does not exist.
    PathNotAllowed,
    /// Requested file or directory does not exist.
    FileNotFound,
    /// Upload exceeded the single-file size limit.
    UploadTooLarge,
    /// Upload with `conflict: "fail"` hit an existing file.
    TargetExists,
}

impl ErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ModuleDisabled => "MODULE_DISABLED",
            Self::ModuleUnavailable => "MODULE_UNAVAILABLE",
            Self::PlanRequired => "PLAN_REQUIRED",
            Self::PlanStale => "PLAN_STALE",
            Self::ServiceNotFound => "SERVICE_NOT_FOUND",
            Self::Unauthorized => "UNAUTHORIZED",
            Self::Forbidden => "FORBIDDEN",
            Self::InvalidRequest => "INVALID_REQUEST",
            Self::Internal => "INTERNAL",
            Self::Unsupported => "UNSUPPORTED",
            Self::RateLimited => "RATE_LIMITED",
            Self::NotImplemented => "NOT_IMPLEMENTED",
            Self::PathNotAllowed => "PATH_NOT_ALLOWED",
            Self::FileNotFound => "FILE_NOT_FOUND",
            Self::UploadTooLarge => "UPLOAD_TOO_LARGE",
            Self::TargetExists => "TARGET_EXISTS",
        }
    }
}

/// Error response body for every `/api/v1` endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiError {
    pub code: ErrorCode,
    pub message: String,
    pub request_id: String,
}

impl ApiError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            request_id: Uuid::new_v4().to_string(),
        }
    }

    pub fn with_request_id(mut self, request_id: impl Into<String>) -> Self {
        self.request_id = request_id.into();
        self
    }
}

/// Lifecycle state of an asynchronous operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

/// An asynchronous job as returned by `GET /api/v1/jobs/{id}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    pub status: JobStatus,
    pub action: String,
    pub target: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub created_at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<u64>,
}

/// State of a module as shown in the desktop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleState {
    Unavailable,
    Disabled,
    Active,
    External,
    Degraded,
}

/// Host overview returned by `GET /api/v1/system`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemInfo {
    pub hostname: String,
    pub distro: String,
    pub kernel: String,
    pub uptime_seconds: u64,
}

/// One module entry returned by `GET /api/v1/modules`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleSummary {
    pub id: String,
    pub version: String,
    pub name: LocalizedName,
    pub state: ModuleState,
    pub provider: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub permissions: Vec<String>,
    pub providers: Vec<String>,
    /// Addresses of an external service (docs/modules.md: one link per
    /// service level, "链接" stores the address and opens it in a new tab).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_urls: Option<ExternalUrls>,
}

/// Internal and external addresses of an external service; the shell opens
/// the one matching how the browser reaches Nastra, defaulting to internal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalUrls {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub internal: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external: Option<String>,
}

/// Bilingual display name from `manifest.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalizedName {
    pub zh: String,
    pub en: String,
}

/// A systemd unit as exposed by the services module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceUnit {
    pub name: String,
    pub description: String,
    pub active_state: String,
    pub sub_state: String,
    pub load_state: String,
    pub enabled: bool,
}

/// A single journal log entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntry {
    pub timestamp: u64,
    pub unit: String,
    pub priority: u8,
    pub message: String,
    pub cursor: String,
}

/// Query parameters for `GET /api/v1/modules/logs/entries`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogQuery {
    pub unit: Option<String>,
    // `kernel` is an optional filter (docs/api.md); absent means false.
    #[serde(default)]
    pub kernel: bool,
    pub priority: Option<u8>,
    pub since: Option<u64>,
    pub cursor: Option<String>,
}

/// A step inside a dangerous-operation plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanStep {
    pub description: String,
    pub operation: String,
}

/// A two-step plan for dangerous operations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub id: String,
    pub action: String,
    pub target: String,
    pub steps: Vec<PlanStep>,
    pub impact: String,
    pub resource_fingerprint: String,
    pub created_at: u64,
    pub expires_at: u64,
}

/// SSE event frames emitted by `/api/v1/events` and log streams.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum Event {
    #[serde(rename = "job.progress")]
    JobProgress { job: Job },
    #[serde(rename = "job.finished")]
    JobFinished { job: Job },
    #[serde(rename = "module.changed")]
    ModuleChanged { id: String, state: ModuleState },
    #[serde(rename = "unit.changed")]
    UnitChanged {
        name: String,
        active_state: String,
        sub_state: String,
    },
    #[serde(rename = "log.entry")]
    LogEntry { entry: LogEntry },
    #[serde(rename = "heartbeat")]
    Heartbeat { timestamp: u64 },
}

/// Whitelisted privileged operations accepted by `nastra-agent`.
///
/// There is deliberately no arbitrary command variant. Serialization uses
/// `#[serde(tag = "op", content = "args")]` per `docs/security.md`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", content = "args")]
pub enum AgentRequest {
    StartUnit { name: String },
    StopUnit { name: String },
    RestartUnit { name: String },
    EnableUnit { name: String },
    DisableUnit { name: String },
}

impl AgentRequest {
    pub fn unit_name(&self) -> &str {
        match self {
            Self::StartUnit { name }
            | Self::StopUnit { name }
            | Self::RestartUnit { name }
            | Self::EnableUnit { name }
            | Self::DisableUnit { name } => name,
        }
    }

    pub fn op_name(&self) -> &'static str {
        match self {
            Self::StartUnit { .. } => "start",
            Self::StopUnit { .. } => "stop",
            Self::RestartUnit { .. } => "restart",
            Self::EnableUnit { .. } => "enable",
            Self::DisableUnit { .. } => "disable",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_query_kernel_is_optional_on_the_wire() {
        // docs/api.md lists `kernel` as one of several optional filters; a
        // query without it must deserialize (regression: it used to be a
        // required bool and every plain `?unit=...` request 400'd).
        let query: LogQuery = serde_urlencoded::from_str("unit=ssh.service").unwrap();
        assert!(!query.kernel);
        assert_eq!(query.unit.as_deref(), Some("ssh.service"));
        let query: LogQuery = serde_urlencoded::from_str("kernel=true").unwrap();
        assert!(query.kernel);
    }

    #[test]
    fn error_code_wire_names_are_screaming_snake_case() {
        assert_eq!(
            serde_json::to_value(ErrorCode::ModuleDisabled).unwrap(),
            serde_json::json!("MODULE_DISABLED")
        );
        assert_eq!(
            serde_json::to_value(ErrorCode::PlanStale).unwrap(),
            serde_json::json!("PLAN_STALE")
        );
        assert_eq!(
            serde_json::to_value(ErrorCode::ServiceNotFound).unwrap(),
            serde_json::json!("SERVICE_NOT_FOUND")
        );
        assert_eq!(
            serde_json::to_value(ErrorCode::ModuleUnavailable).unwrap(),
            serde_json::json!("MODULE_UNAVAILABLE")
        );
        assert_eq!(
            serde_json::to_value(ErrorCode::NotImplemented).unwrap(),
            serde_json::json!("NOT_IMPLEMENTED")
        );
        assert_eq!(
            serde_json::to_value(ErrorCode::PathNotAllowed).unwrap(),
            serde_json::json!("PATH_NOT_ALLOWED")
        );
        assert_eq!(
            serde_json::to_value(ErrorCode::FileNotFound).unwrap(),
            serde_json::json!("FILE_NOT_FOUND")
        );
        assert_eq!(
            serde_json::to_value(ErrorCode::UploadTooLarge).unwrap(),
            serde_json::json!("UPLOAD_TOO_LARGE")
        );
        assert_eq!(
            serde_json::to_value(ErrorCode::TargetExists).unwrap(),
            serde_json::json!("TARGET_EXISTS")
        );
    }

    #[test]
    fn api_error_body_shape() {
        let err = ApiError::new(ErrorCode::PlanRequired, "plan required").with_request_id("req-1");
        assert_eq!(
            serde_json::to_value(err).unwrap(),
            serde_json::json!({
                "code": "PLAN_REQUIRED",
                "message": "plan required",
                "request_id": "req-1"
            })
        );
    }

    #[test]
    fn agent_request_tag_op_shape() {
        let req = AgentRequest::RestartUnit {
            name: "ssh.service".into(),
        };
        assert_eq!(
            serde_json::to_value(&req).unwrap(),
            serde_json::json!({"op": "RestartUnit", "args": {"name": "ssh.service"}})
        );
        assert!(
            serde_json::from_value::<AgentRequest>(
                serde_json::json!({"op": "Exec", "args": {"cmd": "rm -rf /"}})
            )
            .is_err()
        );
    }

    #[test]
    fn job_status_wire_names_match_docs() {
        for (status, wire) in [
            (JobStatus::Queued, "queued"),
            (JobStatus::Running, "running"),
            (JobStatus::Succeeded, "succeeded"),
            (JobStatus::Failed, "failed"),
            (JobStatus::Cancelled, "cancelled"),
        ] {
            assert_eq!(
                serde_json::to_value(status).unwrap(),
                serde_json::json!(wire)
            );
        }
    }

    #[test]
    fn module_states_are_snake_case() {
        assert_eq!(
            serde_json::to_value(ModuleState::Unavailable).unwrap(),
            serde_json::json!("unavailable")
        );
        assert_eq!(
            serde_json::to_value(ModuleState::External).unwrap(),
            serde_json::json!("external")
        );
    }

    #[test]
    fn event_tag_shape() {
        let ev = Event::Heartbeat { timestamp: 42 };
        assert_eq!(
            serde_json::to_value(ev).unwrap(),
            serde_json::json!({"type": "heartbeat", "timestamp": 42})
        );
    }

    #[test]
    fn event_names_match_docs() {
        let state = ModuleState::Active;
        assert_eq!(
            serde_json::to_value(Event::ModuleChanged {
                id: "services".into(),
                state
            })
            .unwrap()["type"],
            "module.changed"
        );
        assert_eq!(
            serde_json::to_value(Event::UnitChanged {
                name: "ssh.service".into(),
                active_state: "active".into(),
                sub_state: "running".into(),
            })
            .unwrap()["type"],
            "unit.changed"
        );
        assert_eq!(
            serde_json::to_value(Event::LogEntry {
                entry: LogEntry {
                    timestamp: 1,
                    unit: "ssh.service".into(),
                    priority: 6,
                    message: "x".into(),
                    cursor: "c1".into(),
                }
            })
            .unwrap()["type"],
            "log.entry"
        );
    }
}
