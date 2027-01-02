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
    /// The account has 2FA enabled and the request lacks or carries a wrong
    /// `code` (docs/api.md; the login first step uses `status:
    /// "two_factor_required"` instead of an error).
    TwoFactorRequired,
    /// WebAuthn credential failed verification; the reason is never
    /// distinguished, to prevent enumeration (docs/api.md, "Passkey").
    PasskeyVerificationFailed,
    /// The requested passkey does not exist.
    PasskeyNotFound,
    /// WebAuthn is disabled or unavailable on this host.
    PasskeyNotSupported,
    /// The requested resource does not exist (RBAC: roles, bindings, users).
    NotFound,
    /// The role is builtin: its name and permission set are immutable and it
    /// can never be deleted or unbound (docs/access.md, RBAC).
    RoleImmutable,
    /// A role with this name already exists.
    RoleNameTaken,
    /// Users still reference the role; move them to another role first.
    RoleInUse,
    /// The permission name is not part of the permission catalog.
    UnknownPermission,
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
            Self::TwoFactorRequired => "TWO_FACTOR_REQUIRED",
            Self::PasskeyVerificationFailed => "PASSKEY_VERIFICATION_FAILED",
            Self::PasskeyNotFound => "PASSKEY_NOT_FOUND",
            Self::PasskeyNotSupported => "PASSKEY_NOT_SUPPORTED",
            Self::NotFound => "NOT_FOUND",
            Self::RoleImmutable => "ROLE_IMMUTABLE",
            Self::RoleNameTaken => "ROLE_NAME_TAKEN",
            Self::RoleInUse => "ROLE_IN_USE",
            Self::UnknownPermission => "UNKNOWN_PERMISSION",
        }
    }
}

/// Error response body for every `/api/v1` endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiError {
    pub code: ErrorCode,
    pub message: String,
    pub request_id: String,
    /// Optional structured detail (docs/api.md: a `403` carries
    /// `details.required` naming the permission the caller lacks).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,
}

impl ApiError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            request_id: Uuid::new_v4().to_string(),
            details: None,
        }
    }

    pub fn with_details(mut self, details: serde_json::Value) -> Self {
        self.details = Some(details);
        self
    }

    pub fn with_request_id(mut self, request_id: impl Into<String>) -> Self {
        self.request_id = request_id.into();
        self
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.message)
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

/// Validate a systemd unit name on the wire: no slashes, NULs, whitespace,
/// or `..`, and not a leading `.` or `-`. Shared by `nastra-agent` (which
/// re-validates every request) and `nastra-web` (which rejects obviously
/// invalid names up front), so both sides agree on what a name is.
pub fn is_valid_unit_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 256
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@' | ':' | '\\'))
        && !name.contains("..")
        && !name.starts_with('.')
        && !name.starts_with('-')
}

/// Agent IPC protocol major version.
///
/// Major 2 (P2 of docs/privileged-architecture-plan.md) enforces the
/// handshake: the agent refuses any envelope whose major differs, and a
/// failed handshake closes the connection without executing anything.
/// Bumping the major is a wire-breaking change (new enforced fields, new
/// operations); minor covers additive, backward-compatible changes.
pub const AGENT_PROTOCOL_MAJOR: u32 = 2;
/// Agent IPC protocol minor version (additive changes within a major).
pub const AGENT_PROTOCOL_MINOR: u32 = 0;

/// The `version` field every [`AgentEnvelope`] carries: the protocol major.
/// The agent rejects any envelope whose value differs from this.
pub const AGENT_PROTOCOL_VERSION: u32 = AGENT_PROTOCOL_MAJOR;

/// Device identity fingerprint captured at plan time and re-checked by the
/// agent at apply time, so a device that renumbered (`/dev/sdb` → `/dev/sdc`)
/// between plan and apply is not formatted. The serial is advisory: some
/// bridges do not report one, so it is only compared when present.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceFingerprint {
    /// Kernel device name (`sdb1`), resolved from the device path.
    pub name: String,
    /// Device size in bytes.
    pub size_bytes: u64,
    /// Serial number when the device reports one; not a sole identity basis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub serial: Option<String>,
}

/// Operations accepted by `nastra-agent` over its Unix socket.
///
/// Grouped by capability: **System** (read-only observation plus the five
/// whitelisted unit operations and the capability probe), **Storage**
/// (mount/unmount), **Format** (destructive wipefs/mkfs with a device
/// identity fingerprint), **HostPower** (reboot/shutdown, CPU power, disk
/// standby) and **Files** (controlled `nastra-files` worker launches).
/// Storage and Format carry constrained parameters (device identifiers,
/// mount points, whitelisted filesystem types) — the agent re-validates
/// and parses them itself and never forwards anything to a shell. There is
/// deliberately no arbitrary command variant. Serialization uses
/// `#[serde(tag = "op", content = "args")]` per `docs/security.md`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", content = "args")]
pub enum AgentRequest {
    // --- System: read-only observation -----------------------------------
    /// List all loaded units (read-only).
    ListUnits,
    /// Read the status of one unit (read-only).
    GetUnit {
        name: String,
    },
    /// Read-only capability probe: which privileged operations the agent
    /// can actually perform. `nastra-web` asks this instead of reading its
    /// own (now unprivileged) process capabilities.
    Capabilities,
    // --- System: whitelisted unit operations ------------------------------
    StartUnit {
        name: String,
    },
    StopUnit {
        name: String,
    },
    RestartUnit {
        name: String,
    },
    EnableUnit {
        name: String,
    },
    DisableUnit {
        name: String,
    },
    // --- Storage -----------------------------------------------------------
    /// Mount `device` at `mountpoint` with `fstype` and whitelisted options.
    Mount {
        device: String,
        mountpoint: String,
        fstype: String,
        options: Vec<String>,
    },
    /// Unmount one mount point. `device` is the device the mount is expected
    /// to correspond to; when present the agent refuses a mount point that
    /// now carries a different device.
    Unmount {
        mountpoint: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        device: Option<String>,
    },
    // --- Format (destructive) ----------------------------------------------
    /// Wipe signatures on `device` and create filesystem `fstype`.
    /// `fingerprint` is the device identity captured at plan time; the agent
    /// re-verifies it independently before touching the device.
    Format {
        device: String,
        fstype: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fingerprint: Option<DeviceFingerprint>,
    },
    // --- HostPower ----------------------------------------------------------
    /// Request a scheduled reboot through logind.
    Reboot,
    /// Request a scheduled shutdown through logind.
    Shutdown,
    /// Apply CPU frequency scaling settings (cpufreq sysfs writes). Every
    /// field optional, at least one required; the agent validates against
    /// the hardware limits itself.
    ApplyCpuPower {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        governor: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_freq_khz: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_freq_khz: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        energy_performance_preference: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        boost: Option<bool>,
    },
    /// Update the disk-standby watcher policy. `nastra-web` owns the user-
    /// facing configuration; the agent only executes the watcher.
    SetDiskSleep {
        enabled: bool,
        idle_minutes: u32,
    },
    /// Put one rotational disk into standby immediately.
    SleepDisk {
        device: String,
    },
    // --- Files (controlled worker launch) -----------------------------------
    /// Launch a `nastra-files` worker for a copy/move. The agent validates
    /// the paths against its own allowed-dirs configuration and resolves the
    /// drop target from the system user database; `run_as_uid` is a hint the
    /// agent verifies (must be a real, non-root user), never trusted blindly.
    RunFileWorker {
        source: String,
        target: String,
        #[serde(default = "default_worker_mode")]
        mode: String,
        #[serde(default = "default_worker_conflict")]
        conflict: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_as_uid: Option<u32>,
    },
}

fn default_worker_mode() -> String {
    "copy".to_string()
}

fn default_worker_conflict() -> String {
    "fail".to_string()
}

impl AgentRequest {
    /// The unit name this request operates on, when it is a unit request.
    pub fn unit_name(&self) -> Option<&str> {
        match self {
            Self::GetUnit { name }
            | Self::StartUnit { name }
            | Self::StopUnit { name }
            | Self::RestartUnit { name }
            | Self::EnableUnit { name }
            | Self::DisableUnit { name } => Some(name),
            _ => None,
        }
    }

    /// Stable snake_case operation name for audit logs and error messages.
    pub fn op_name(&self) -> &'static str {
        match self {
            Self::ListUnits => "list_units",
            Self::GetUnit { .. } => "get_unit",
            Self::Capabilities => "capabilities",
            Self::StartUnit { .. } => "start",
            Self::StopUnit { .. } => "stop",
            Self::RestartUnit { .. } => "restart",
            Self::EnableUnit { .. } => "enable",
            Self::DisableUnit { .. } => "disable",
            Self::Mount { .. } => "mount",
            Self::Unmount { .. } => "unmount",
            Self::Format { .. } => "format",
            Self::Reboot => "reboot",
            Self::Shutdown => "shutdown",
            Self::ApplyCpuPower { .. } => "apply_cpu_power",
            Self::SetDiskSleep { .. } => "set_disk_sleep",
            Self::SleepDisk { .. } => "sleep_disk",
            Self::RunFileWorker { .. } => "run_file_worker",
        }
    }

    /// The main target of the operation (unit name, device, or mount point)
    /// for the audit log line.
    pub fn audit_target(&self) -> String {
        match self {
            Self::ListUnits | Self::Capabilities => "*".to_string(),
            Self::GetUnit { name }
            | Self::StartUnit { name }
            | Self::StopUnit { name }
            | Self::RestartUnit { name }
            | Self::EnableUnit { name }
            | Self::DisableUnit { name } => name.clone(),
            Self::Mount {
                device, mountpoint, ..
            } => format!("{device} -> {mountpoint}"),
            Self::Unmount { mountpoint, .. } => mountpoint.clone(),
            Self::Format { device, fstype, .. } => format!("{device} as {fstype}"),
            Self::Reboot | Self::Shutdown => "host".to_string(),
            Self::ApplyCpuPower { .. } => "cpufreq".to_string(),
            Self::SetDiskSleep {
                enabled,
                idle_minutes,
            } => {
                format!("disk_sleep enabled={enabled} idle_minutes={idle_minutes}")
            }
            Self::SleepDisk { device } => device.clone(),
            Self::RunFileWorker { source, target, .. } => format!("{source} -> {target}"),
        }
    }
}

/// One framed agent request: correlation id, protocol version, and the
/// operation itself. The envelope flattens the tagged [`AgentRequest`], so
/// the wire frame is `{"id": "...", "op": "StartUnit", "args": {...}}`.
///
/// `id` is optional on the wire (an absent id gets a fresh one on the agent
/// side) so hand-rolled probes keep working; `version` defaults to
/// [`AGENT_PROTOCOL_VERSION`] until P5 enforces negotiation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentEnvelope {
    #[serde(default)]
    pub id: String,
    #[serde(default = "current_protocol_version")]
    pub version: u32,
    #[serde(flatten)]
    pub request: AgentRequest,
}

fn current_protocol_version() -> u32 {
    AGENT_PROTOCOL_VERSION
}

/// One framed agent response: correlation id, outcome, structured error and
/// (for read-only operations) the result payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentResponse {
    pub id: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ApiError>,
    /// Result payload for read-only operations (`ListUnits`, `GetUnit`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
}

impl AgentResponse {
    /// A successful response with no payload.
    pub fn succeeded(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            ok: true,
            error: None,
            data: None,
        }
    }

    /// A failed response carrying the structured [`ApiError`].
    pub fn failed(id: impl Into<String>, error: ApiError) -> Self {
        Self {
            id: id.into(),
            ok: false,
            error: Some(error),
            data: None,
        }
    }

    /// Attach a result payload (read-only operations).
    pub fn with_data(mut self, data: serde_json::Value) -> Self {
        self.data = Some(data);
        self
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
    fn agent_request_covers_storage_format_and_power() {
        let mount: AgentRequest = serde_json::from_value(serde_json::json!({
            "op": "Mount",
            "args": {
                "device": "/dev/sdb1",
                "mountpoint": "/mnt/data",
                "fstype": "ext4",
                "options": ["ro", "noatime"]
            }
        }))
        .unwrap();
        assert_eq!(mount.op_name(), "mount");
        assert_eq!(mount.audit_target(), "/dev/sdb1 -> /mnt/data");

        let format: AgentRequest = serde_json::from_value(serde_json::json!({
            "op": "Format",
            "args": {"device": "/dev/sdb1", "fstype": "xfs"}
        }))
        .unwrap();
        assert_eq!(format.op_name(), "format");
        assert_eq!(
            format,
            AgentRequest::Format {
                device: "/dev/sdb1".into(),
                fstype: "xfs".into(),
                label: None,
                fingerprint: None,
            }
        );

        // The fingerprint travels with the format request when present.
        let with_fingerprint: AgentRequest = serde_json::from_value(serde_json::json!({
            "op": "Format",
            "args": {
                "device": "/dev/sdb1",
                "fstype": "xfs",
                "fingerprint": {"name": "sdb1", "size_bytes": 2_000_000_000_000u64, "serial": "BBB222"}
            }
        }))
        .unwrap();
        assert_eq!(
            with_fingerprint,
            AgentRequest::Format {
                device: "/dev/sdb1".into(),
                fstype: "xfs".into(),
                label: None,
                fingerprint: Some(DeviceFingerprint {
                    name: "sdb1".into(),
                    size_bytes: 2000000000000,
                    serial: Some("BBB222".into()),
                }),
            }
        );

        for (json, expected) in [
            (
                serde_json::json!({"op": "Unmount", "args": {"mountpoint": "/mnt/data"}}),
                "unmount",
            ),
            (serde_json::json!({"op": "Reboot"}), "reboot"),
            (serde_json::json!({"op": "Shutdown"}), "shutdown"),
            (serde_json::json!({"op": "ListUnits"}), "list_units"),
            (serde_json::json!({"op": "Capabilities"}), "capabilities"),
            (
                serde_json::json!({"op": "ApplyCpuPower", "args": {"governor": "powersave"}}),
                "apply_cpu_power",
            ),
            (
                serde_json::json!({"op": "SetDiskSleep", "args": {"enabled": true, "idle_minutes": 30}}),
                "set_disk_sleep",
            ),
            (
                serde_json::json!({"op": "SleepDisk", "args": {"device": "/dev/sda"}}),
                "sleep_disk",
            ),
            (
                serde_json::json!({"op": "RunFileWorker", "args": {"source": "/srv/a", "target": "/srv/b"}}),
                "run_file_worker",
            ),
        ] {
            let req: AgentRequest = serde_json::from_value(json).unwrap();
            assert_eq!(req.op_name(), expected);
        }

        // RunFileWorker defaults its mode/conflict on the wire.
        let worker: AgentRequest = serde_json::from_value(serde_json::json!({
            "op": "RunFileWorker",
            "args": {"source": "/srv/a", "target": "/srv/b"}
        }))
        .unwrap();
        assert_eq!(
            worker,
            AgentRequest::RunFileWorker {
                source: "/srv/a".into(),
                target: "/srv/b".into(),
                mode: "copy".into(),
                conflict: "fail".into(),
                run_as_uid: None,
            }
        );

        // Still no arbitrary command variant.
        assert!(
            serde_json::from_value::<AgentRequest>(serde_json::json!({"op": "Shell"})).is_err()
        );
    }

    #[test]
    fn agent_envelope_carries_id_and_version() {
        let frame: AgentEnvelope = serde_json::from_str(
            r#"{"id":"req-1","op":"StartUnit","args":{"name":"ssh.service"}}"#,
        )
        .unwrap();
        assert_eq!(frame.id, "req-1");
        assert_eq!(frame.version, AGENT_PROTOCOL_VERSION);
        assert_eq!(
            frame.request,
            AgentRequest::StartUnit {
                name: "ssh.service".into()
            }
        );

        // A bare request without id or version still parses (id stays empty;
        // the agent assigns one), so hand-rolled probes keep working.
        let bare: AgentEnvelope = serde_json::from_str(r#"{"op":"Reboot"}"#).unwrap();
        assert_eq!(bare.id, "");
        assert_eq!(bare.version, AGENT_PROTOCOL_VERSION);
        assert_eq!(bare.request, AgentRequest::Reboot);
    }

    #[test]
    fn agent_response_shape() {
        let ok = AgentResponse::succeeded("req-1");
        assert_eq!(
            serde_json::to_value(&ok).unwrap(),
            serde_json::json!({"id": "req-1", "ok": true})
        );
        let failed = AgentResponse::failed(
            "req-2",
            ApiError::new(ErrorCode::InvalidRequest, "bad device").with_request_id("req-2"),
        );
        let value = serde_json::to_value(&failed).unwrap();
        assert_eq!(value["ok"], serde_json::json!(false));
        assert_eq!(value["error"]["code"], serde_json::json!("INVALID_REQUEST"));
    }

    #[test]
    fn unit_name_validation_matches_agent_rules() {
        assert!(is_valid_unit_name("ssh.service"));
        assert!(is_valid_unit_name("user@0.service"));
        assert!(!is_valid_unit_name(""));
        assert!(!is_valid_unit_name("../etc"));
        assert!(!is_valid_unit_name(".hidden"));
        assert!(!is_valid_unit_name("ssh service"));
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
