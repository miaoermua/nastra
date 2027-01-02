//! Whitelisted request validation and execution for the agent socket.
//!
//! The agent never trusts the caller: every [`AgentRequest`] is re-validated
//! here (device paths, mount points, option and filesystem whitelists, unit
//! names) before anything runs, and execution goes through the platform
//! crate (`mounts`, `format`) or the D-Bus backends in this crate. Every
//! request produces exactly one audit log line carrying the operation, the
//! caller UID, the target and the outcome.
//!
//! The mount/format executors are traits so the whole validation path stays
//! unit-testable without real devices; [`PlatformMounts`] and
//! [`PlatformFormat`] are the production implementations.

use crate::backend::{BackendError, SystemdBackend, UnitOp};
use crate::logind::{LogindBackend, LogindError, PowerAction};
use nastra_platform::capability::SystemRunner;
use nastra_platform::format::{
    DeviceIdentity, FormatHost, SystemFormatHost, device_identity, format_device,
    is_allowed_format_type, is_system_device, validate_label,
};
use nastra_platform::mounts::{
    inspect_device, mount_device, mounted_at, normalize_mount_options, umount_at, validate_device,
    validate_mountpoint,
};
use nastra_protocol::{AgentRequest, ApiError, ErrorCode, is_valid_unit_name};
use std::sync::Arc;
use tracing::{info, warn};

/// Independent facts about a device the agent checks before formatting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceGuard {
    /// The device node exists.
    pub exists: bool,
    /// The device (or a partition of it) is mounted.
    pub mounted: bool,
    /// The device carries the root filesystem.
    pub system_disk: bool,
    /// The kernel reports the device read-only.
    pub read_only: bool,
}

/// Mount/unmount execution. Production uses [`PlatformMounts`]; tests inject
/// a fake so no real `mount` runs.
pub trait MountExecutor: Send + Sync {
    /// Whether the device node exists according to `lsblk`.
    fn device_exists(&self, device: &str) -> Result<bool, String>;
    /// Whether something is mounted at the mount point (`findmnt`).
    fn is_mounted(&self, mountpoint: &str) -> Result<bool, String>;
    /// Create the mount point directory when missing.
    fn ensure_mount_dir(&self, mountpoint: &str) -> Result<(), String>;
    /// Run the mount.
    fn mount(
        &self,
        device: &str,
        mountpoint: &str,
        fstype: &str,
        options: &[String],
    ) -> Result<(), String>;
    /// Run the umount.
    fn umount(&self, mountpoint: &str) -> Result<(), String>;
}

/// Production mount executor: util-linux through the platform runner.
#[derive(Debug, Default, Clone, Copy)]
pub struct PlatformMounts;

impl MountExecutor for PlatformMounts {
    fn device_exists(&self, device: &str) -> Result<bool, String> {
        Ok(inspect_device(&SystemRunner, device)?.is_some())
    }

    fn is_mounted(&self, mountpoint: &str) -> Result<bool, String> {
        Ok(mounted_at(&SystemRunner, mountpoint)?.is_some())
    }

    fn ensure_mount_dir(&self, mountpoint: &str) -> Result<(), String> {
        std::fs::create_dir_all(mountpoint)
            .map_err(|e| format!("mount point directory could not be created: {e}"))
    }

    fn mount(
        &self,
        device: &str,
        mountpoint: &str,
        fstype: &str,
        options: &[String],
    ) -> Result<(), String> {
        mount_device(&SystemRunner, device, mountpoint, fstype, options)
    }

    fn umount(&self, mountpoint: &str) -> Result<(), String> {
        umount_at(&SystemRunner, mountpoint)
    }
}

/// Format execution with the independent guard checks. Production uses
/// [`PlatformFormat`]; tests inject a fake so no real `wipefs`/`mkfs` runs.
pub trait FormatExecutor: Send + Sync {
    /// Gather the guard facts for one device. `Err` means the checks could
    /// not be completed (missing tooling), which the validator refuses.
    fn guard(&self, device: &str) -> Result<DeviceGuard, String>;
    /// Run wipefs + mkfs.
    fn format(&self, device: &str, fstype: &str, label: Option<&str>) -> Result<(), String>;
}

/// Production format executor: platform `format_device` plus identity checks.
#[derive(Debug, Default, Clone, Copy)]
pub struct PlatformFormat;

impl FormatExecutor for PlatformFormat {
    fn guard(&self, device: &str) -> Result<DeviceGuard, String> {
        let identity: Option<DeviceIdentity> =
            device_identity(&SystemRunner, std::path::Path::new("/sys"), device)?;
        let Some(identity) = identity else {
            return Ok(DeviceGuard {
                exists: false,
                mounted: false,
                system_disk: false,
                read_only: false,
            });
        };
        let root_source = SystemFormatHost.root_source();
        let root_source = root_source
            .filter(|source| !source.is_empty())
            .ok_or_else(|| {
                "the root filesystem source could not be determined; refusing to format".to_string()
            })?;
        Ok(DeviceGuard {
            exists: true,
            mounted: identity.mounted,
            system_disk: is_system_device(&identity.path, Some(&root_source)),
            read_only: identity.read_only == Some(true),
        })
    }

    fn format(&self, device: &str, fstype: &str, label: Option<&str>) -> Result<(), String> {
        format_device(&SystemRunner, device, fstype, label)
    }
}

/// A filesystem type token safe to pass to `mount -t`: alphanumeric with
/// `+ - _ .`, at most 32 characters.
fn is_safe_fstype_token(fstype: &str) -> bool {
    !fstype.is_empty()
        && fstype.len() <= 32
        && fstype
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '_' | '.'))
}

/// Structured error for a refused parameter.
fn invalid(message: impl Into<String>) -> ApiError {
    ApiError::new(ErrorCode::InvalidRequest, message)
}

/// Independently validate one request's parameters. The agent does not trust
/// the caller's plan: every constraint is re-checked here.
pub fn validate(request: &AgentRequest) -> Result<(), ApiError> {
    match request {
        AgentRequest::ListUnits => Ok(()),
        AgentRequest::GetUnit { name }
        | AgentRequest::StartUnit { name }
        | AgentRequest::StopUnit { name }
        | AgentRequest::RestartUnit { name }
        | AgentRequest::EnableUnit { name }
        | AgentRequest::DisableUnit { name } => {
            if is_valid_unit_name(name) {
                Ok(())
            } else {
                Err(invalid(format!("invalid unit name: {name}")))
            }
        }
        AgentRequest::Mount {
            device,
            mountpoint,
            fstype,
            options,
        } => {
            validate_device(device).map_err(invalid)?;
            validate_mountpoint(mountpoint).map_err(invalid)?;
            if !is_safe_fstype_token(fstype) {
                return Err(invalid(format!("unsupported filesystem type: {fstype}")));
            }
            // Re-normalize against the whitelist so nothing outside it can
            // reach `mount -o` even if the caller sent something odd.
            normalize_mount_options(options).map_err(invalid)?;
            Ok(())
        }
        AgentRequest::Unmount { mountpoint } => {
            validate_mountpoint(mountpoint).map_err(invalid)?;
            Ok(())
        }
        AgentRequest::Format {
            device,
            fstype,
            label,
        } => {
            validate_device(device).map_err(invalid)?;
            if !is_allowed_format_type(fstype) {
                return Err(invalid(format!("unsupported filesystem type: {fstype}")));
            }
            if let Some(label) = label {
                validate_label(label).map_err(invalid)?;
            }
            Ok(())
        }
        AgentRequest::Reboot | AgentRequest::Shutdown => Ok(()),
    }
}

/// The backends and executors one agent process dispatches against.
pub struct AgentExec<B: SystemdBackend, L: LogindBackend> {
    /// systemd unit backend (D-Bus on Linux, mock off-target).
    pub systemd: Arc<B>,
    /// logind power backend (D-Bus on Linux, mock off-target).
    pub logind: Arc<L>,
    /// Mount/unmount executor.
    pub mounts: Arc<dyn MountExecutor>,
    /// Format executor.
    pub formats: Arc<dyn FormatExecutor>,
}

/// Map a mount/format executor failure onto an [`ApiError`].
fn executor_error(error: String) -> ApiError {
    ApiError::new(ErrorCode::Internal, error)
}

/// Validate and execute one agent request, producing the audit line.
///
/// `request_id` and `caller_uid` come from the framed envelope and the peer
/// credentials; both land in the audit log. Read-only operations return the
/// result payload; everything else returns `None`.
pub async fn execute<B: SystemdBackend, L: LogindBackend>(
    exec: &AgentExec<B, L>,
    request_id: &str,
    caller_uid: u32,
    request: &AgentRequest,
) -> Result<Option<serde_json::Value>, ApiError> {
    if let Err(error) = validate(request) {
        warn!(
            op = request.op_name(),
            target = %request.audit_target(),
            request_id,
            caller_uid,
            error = %error.message,
            "agent audit: request refused"
        );
        return Err(error);
    }
    let outcome = run(exec, request).await;
    match &outcome {
        Ok(_) => info!(
            op = request.op_name(),
            target = %request.audit_target(),
            request_id,
            caller_uid,
            "agent audit: operation succeeded"
        ),
        Err(error) => warn!(
            op = request.op_name(),
            target = %request.audit_target(),
            request_id,
            caller_uid,
            code = error.code.as_str(),
            error = %error.message,
            "agent audit: operation failed"
        ),
    }
    outcome
}

/// Execute a validated request against the backends.
async fn run<B: SystemdBackend, L: LogindBackend>(
    exec: &AgentExec<B, L>,
    request: &AgentRequest,
) -> Result<Option<serde_json::Value>, ApiError> {
    match request {
        AgentRequest::ListUnits => {
            let units = exec.systemd.list_units().await.map_err(unit_error)?;
            serde_json::to_value(units)
                .map(Some)
                .map_err(|e| executor_error(format!("unit list encoding: {e}")))
        }
        AgentRequest::GetUnit { name } => {
            let unit = exec
                .systemd
                .get_unit_status(name)
                .await
                .map_err(unit_error)?;
            serde_json::to_value(unit)
                .map(Some)
                .map_err(|e| executor_error(format!("unit status encoding: {e}")))
        }
        AgentRequest::StartUnit { name }
        | AgentRequest::StopUnit { name }
        | AgentRequest::RestartUnit { name }
        | AgentRequest::EnableUnit { name }
        | AgentRequest::DisableUnit { name } => {
            let op = match request {
                AgentRequest::StartUnit { .. } => UnitOp::Start,
                AgentRequest::StopUnit { .. } => UnitOp::Stop,
                AgentRequest::RestartUnit { .. } => UnitOp::Restart,
                AgentRequest::EnableUnit { .. } => UnitOp::Enable,
                AgentRequest::DisableUnit { .. } => UnitOp::Disable,
                _ => return Err(invalid("not a unit operation")),
            };
            exec.systemd.apply(op, name).await.map_err(unit_error)?;
            Ok(None)
        }
        AgentRequest::Mount {
            device,
            mountpoint,
            fstype,
            options,
        } => {
            // Independent existence check: the caller's plan is not trusted.
            match exec.mounts.device_exists(device) {
                Ok(false) => {
                    return Err(ApiError::new(
                        ErrorCode::FileNotFound,
                        format!("device {device} does not exist"),
                    ));
                }
                Ok(true) => {}
                Err(reason) => return Err(executor_error(reason)),
            }
            let options = normalize_mount_options(options).map_err(invalid)?;
            exec.mounts
                .ensure_mount_dir(mountpoint)
                .map_err(executor_error)?;
            exec.mounts
                .mount(device, mountpoint, fstype, &options)
                .map_err(executor_error)?;
            Ok(None)
        }
        AgentRequest::Unmount { mountpoint } => {
            match exec.mounts.is_mounted(mountpoint) {
                Ok(false) => {
                    return Err(invalid(format!("{mountpoint} is not mounted")));
                }
                Ok(true) => {}
                Err(reason) => return Err(executor_error(reason)),
            }
            exec.mounts.umount(mountpoint).map_err(executor_error)?;
            Ok(None)
        }
        AgentRequest::Format {
            device,
            fstype,
            label,
        } => {
            // Independent guard: mounted, system-disk and read-only devices
            // are refused even if the caller's plan said otherwise.
            let guard = exec.formats.guard(device).map_err(executor_error)?;
            if !guard.exists {
                return Err(ApiError::new(
                    ErrorCode::FileNotFound,
                    format!("device {device} does not exist"),
                ));
            }
            if guard.system_disk {
                return Err(invalid(format!(
                    "{device} carries the system filesystem and cannot be formatted"
                )));
            }
            if guard.mounted {
                return Err(invalid(format!(
                    "{device} is mounted; unmount it before formatting"
                )));
            }
            if guard.read_only {
                return Err(invalid(format!("{device} is read-only or write-protected")));
            }
            exec.formats
                .format(device, fstype, label.as_deref())
                .map_err(executor_error)?;
            Ok(None)
        }
        AgentRequest::Reboot => exec
            .logind
            .execute(PowerAction::Reboot)
            .await
            .map_err(logind_error)
            .map(|()| None),
        AgentRequest::Shutdown => exec
            .logind
            .execute(PowerAction::PowerOff)
            .await
            .map_err(logind_error)
            .map(|()| None),
    }
}

/// Map a systemd backend error onto an [`ApiError`].
fn unit_error(error: BackendError) -> ApiError {
    match error {
        BackendError::ServiceNotFound(name) => ApiError::new(
            ErrorCode::ServiceNotFound,
            format!("service {name} not found"),
        ),
        BackendError::InvalidUnitName(name) => ApiError::new(
            ErrorCode::InvalidRequest,
            format!("invalid unit name: {name}"),
        ),
        BackendError::Unsupported(msg) => ApiError::new(ErrorCode::Unsupported, msg),
        BackendError::Failed(msg) => ApiError::new(ErrorCode::Internal, msg),
    }
}

/// Map a logind backend error onto an [`ApiError`].
fn logind_error(error: LogindError) -> ApiError {
    match error {
        LogindError::Unsupported(msg) => ApiError::new(ErrorCode::Unsupported, msg),
        LogindError::Failed(msg) => ApiError::new(ErrorCode::Internal, msg),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::MockBackend;
    use crate::logind::MockLogindBackend;

    /// Fake mount executor recording calls.
    #[derive(Debug, Default)]
    struct FakeMounts {
        device_exists: std::sync::atomic::AtomicBool,
        mounted: std::sync::atomic::AtomicBool,
        calls: std::sync::Mutex<Vec<String>>,
    }

    impl MountExecutor for FakeMounts {
        fn device_exists(&self, _device: &str) -> Result<bool, String> {
            Ok(self.device_exists.load(std::sync::atomic::Ordering::SeqCst))
        }
        fn is_mounted(&self, _mountpoint: &str) -> Result<bool, String> {
            Ok(self.mounted.load(std::sync::atomic::Ordering::SeqCst))
        }
        fn ensure_mount_dir(&self, mountpoint: &str) -> Result<(), String> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("mkdir {mountpoint}"));
            Ok(())
        }
        fn mount(
            &self,
            device: &str,
            mountpoint: &str,
            fstype: &str,
            options: &[String],
        ) -> Result<(), String> {
            self.calls.lock().unwrap().push(format!(
                "mount {device} {mountpoint} {fstype} {}",
                options.join(",")
            ));
            Ok(())
        }
        fn umount(&self, mountpoint: &str) -> Result<(), String> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("umount {mountpoint}"));
            Ok(())
        }
    }

    /// Fake format executor recording calls.
    #[derive(Debug)]
    struct FakeFormats {
        guard: DeviceGuard,
        calls: std::sync::Mutex<Vec<String>>,
    }

    impl FakeFormats {
        fn new(guard: DeviceGuard) -> Self {
            Self {
                guard,
                calls: std::sync::Mutex::new(Vec::new()),
            }
        }
    }

    impl FormatExecutor for FakeFormats {
        fn guard(&self, _device: &str) -> Result<DeviceGuard, String> {
            Ok(self.guard)
        }
        fn format(&self, device: &str, fstype: &str, label: Option<&str>) -> Result<(), String> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("format {device} {fstype} {label:?}"));
            Ok(())
        }
    }

    fn ok_guard() -> DeviceGuard {
        DeviceGuard {
            exists: true,
            mounted: false,
            system_disk: false,
            read_only: false,
        }
    }

    fn exec_for(
        mounts: Arc<FakeMounts>,
        formats: Arc<FakeFormats>,
    ) -> AgentExec<MockBackend, MockLogindBackend> {
        AgentExec {
            systemd: Arc::new(MockBackend::with_units(["ssh.service"])),
            logind: Arc::new(MockLogindBackend::new()),
            mounts: Arc::clone(&mounts) as Arc<dyn MountExecutor>,
            formats: Arc::clone(&formats) as Arc<dyn FormatExecutor>,
        }
    }

    fn exec_with(
        mounts: FakeMounts,
        formats: FakeFormats,
    ) -> AgentExec<MockBackend, MockLogindBackend> {
        exec_for(Arc::new(mounts), Arc::new(formats))
    }

    async fn run_case(
        exec: &AgentExec<MockBackend, MockLogindBackend>,
        request: &AgentRequest,
    ) -> Result<Option<serde_json::Value>, ApiError> {
        execute(exec, "req-test", 0, request).await
    }

    #[tokio::test]
    async fn unit_ops_go_through_the_backend() {
        let exec = exec_with(FakeMounts::default(), FakeFormats::new(ok_guard()));
        run_case(
            &exec,
            &AgentRequest::RestartUnit {
                name: "ssh.service".into(),
            },
        )
        .await
        .unwrap();
        assert_eq!(
            exec.systemd.applied.lock().unwrap().as_slice(),
            [(UnitOp::Restart, "ssh.service".to_string())]
        );
    }

    #[tokio::test]
    async fn invalid_unit_name_is_refused_before_execution() {
        let exec = exec_with(FakeMounts::default(), FakeFormats::new(ok_guard()));
        let err = run_case(
            &exec,
            &AgentRequest::StartUnit {
                name: "../evil".into(),
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidRequest);
        assert!(exec.systemd.applied.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn mount_validates_device_mountpoint_and_options() {
        let exec = exec_with(FakeMounts::default(), FakeFormats::new(ok_guard()));
        // Device outside /dev is refused.
        let err = run_case(
            &exec,
            &AgentRequest::Mount {
                device: "/etc/passwd".into(),
                mountpoint: "/mnt/data".into(),
                fstype: "ext4".into(),
                options: vec![],
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidRequest);
        // Mount point outside /mnt is refused.
        let err = run_case(
            &exec,
            &AgentRequest::Mount {
                device: "/dev/sdb1".into(),
                mountpoint: "/etc".into(),
                fstype: "ext4".into(),
                options: vec![],
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidRequest);
        // Options outside the whitelist are refused.
        let err = run_case(
            &exec,
            &AgentRequest::Mount {
                device: "/dev/sdb1".into(),
                mountpoint: "/mnt/data".into(),
                fstype: "ext4".into(),
                options: vec!["uid=0".into()],
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidRequest);
        // A fstype that is not a plain token is refused.
        let err = run_case(
            &exec,
            &AgentRequest::Mount {
                device: "/dev/sdb1".into(),
                mountpoint: "/mnt/data".into(),
                fstype: "ext4 -o uid=0".into(),
                options: vec![],
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidRequest);
    }

    #[tokio::test]
    async fn mount_refuses_missing_device_and_then_executes() {
        let mounts = Arc::new(FakeMounts::default());
        let exec = exec_for(Arc::clone(&mounts), Arc::new(FakeFormats::new(ok_guard())));
        let request = AgentRequest::Mount {
            device: "/dev/sdb1".into(),
            mountpoint: "/mnt/data".into(),
            fstype: "ext4".into(),
            options: vec!["ro".into()],
        };
        let err = run_case(&exec, &request).await.unwrap_err();
        assert_eq!(err.code, ErrorCode::FileNotFound);

        // Flip the fake through the shared Arc.
        mounts
            .device_exists
            .store(true, std::sync::atomic::Ordering::SeqCst);
        run_case(&exec, &request).await.unwrap();
        let calls = mounts.calls.lock().unwrap().clone();
        assert_eq!(
            calls,
            vec!["mkdir /mnt/data", "mount /dev/sdb1 /mnt/data ext4 ro"]
        );
    }

    #[tokio::test]
    async fn unmount_refuses_unmounted_points() {
        let mounts = Arc::new(FakeMounts::default());
        let exec = exec_for(Arc::clone(&mounts), Arc::new(FakeFormats::new(ok_guard())));
        let err = run_case(
            &exec,
            &AgentRequest::Unmount {
                mountpoint: "/mnt/data".into(),
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidRequest);
        mounts
            .mounted
            .store(true, std::sync::atomic::Ordering::SeqCst);
        run_case(
            &exec,
            &AgentRequest::Unmount {
                mountpoint: "/mnt/data".into(),
            },
        )
        .await
        .unwrap();
        assert_eq!(
            mounts.calls.lock().unwrap().as_slice(),
            ["umount /mnt/data"]
        );
    }

    #[tokio::test]
    async fn format_refuses_system_disk_mounted_and_readonly_devices() {
        for guard in [
            DeviceGuard {
                system_disk: true,
                ..ok_guard()
            },
            DeviceGuard {
                mounted: true,
                ..ok_guard()
            },
            DeviceGuard {
                read_only: true,
                ..ok_guard()
            },
        ] {
            let formats = Arc::new(FakeFormats::new(guard));
            let exec = exec_for(FakeMounts::default().into(), Arc::clone(&formats));
            let err = run_case(
                &exec,
                &AgentRequest::Format {
                    device: "/dev/sdb1".into(),
                    fstype: "ext4".into(),
                    label: None,
                },
            )
            .await
            .unwrap_err();
            assert_eq!(err.code, ErrorCode::InvalidRequest);
            assert!(formats.calls.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn format_validates_fstype_and_label_and_executes() {
        let formats = Arc::new(FakeFormats::new(ok_guard()));
        let exec = exec_for(FakeMounts::default().into(), Arc::clone(&formats));
        let err = run_case(
            &exec,
            &AgentRequest::Format {
                device: "/dev/sdb1".into(),
                fstype: "ntfs".into(),
                label: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidRequest);
        let err = run_case(
            &exec,
            &AgentRequest::Format {
                device: "/dev/sdb1".into(),
                fstype: "ext4".into(),
                label: Some("x".repeat(33)),
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidRequest);
        run_case(
            &exec,
            &AgentRequest::Format {
                device: "/dev/sdb1".into(),
                fstype: "ext4".into(),
                label: Some("data".into()),
            },
        )
        .await
        .unwrap();
        assert_eq!(
            formats.calls.lock().unwrap().as_slice(),
            ["format /dev/sdb1 ext4 Some(\"data\")"]
        );
    }

    #[tokio::test]
    async fn power_requests_go_through_logind() {
        let exec = exec_with(FakeMounts::default(), FakeFormats::new(ok_guard()));
        run_case(&exec, &AgentRequest::Reboot).await.unwrap();
        run_case(&exec, &AgentRequest::Shutdown).await.unwrap();
        assert_eq!(
            exec.logind.executed(),
            vec![PowerAction::Reboot, PowerAction::PowerOff]
        );
    }

    #[tokio::test]
    async fn read_operations_return_payloads() {
        let exec = exec_with(FakeMounts::default(), FakeFormats::new(ok_guard()));
        let data = run_case(
            &exec,
            &AgentRequest::GetUnit {
                name: "ssh.service".into(),
            },
        )
        .await
        .unwrap()
        .expect("unit payload");
        assert_eq!(data["name"], serde_json::json!("ssh.service"));
        let list = run_case(&exec, &AgentRequest::ListUnits)
            .await
            .unwrap()
            .expect("unit list");
        assert_eq!(list.as_array().unwrap().len(), 1);
    }

    #[test]
    fn fstype_token_policy() {
        assert!(is_safe_fstype_token("ext4"));
        assert!(is_safe_fstype_token("udf966"));
        assert!(!is_safe_fstype_token(""));
        assert!(!is_safe_fstype_token("ext4 -o rw"));
        assert!(!is_safe_fstype_token("../../etc"));
    }
}
