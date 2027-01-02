//! Whitelisted request validation and execution for the agent socket.
//!
//! The agent never trusts the caller: every [`AgentRequest`] is re-validated
//! here before anything runs, through one unified validation layer split into
//! **Device**, **Mountpoint** and **Filesystem** validators that Mount and
//! Format reuse (docs/privileged-architecture-plan.md P2-A):
//!
//! - a `/dev/` prefix is not identity — the node is resolved through symlinks
//!   and confirmed to be a real block device with sysfs major/minor numbers;
//! - mount points must be real directories under `/mnt` (never symlinks, so
//!   `/mnt/storage -> /etc` cannot escape), and the mount is re-verified
//!   against mountinfo after it runs;
//! - unmount refuses mount points that carry submounts or a different device
//!   than the one the plan expected, and never uses lazy/force;
//! - format checks mountinfo, holders and swap immediately before execution
//!   (inside a process-wide lock that serializes format operations), and
//!   re-verifies the plan-time device fingerprint so a renumbered device is
//!   never wiped;
//! - execution happens through the platform crate or the D-Bus backends in
//!   this crate, with array arguments and never a shell.
//!
//! Every request produces exactly one audit log line carrying the operation,
//! the caller UID, the stable target, the outcome and the failure phase
//! (validation vs execution); sensitive parameters are never logged.
//!
//! The mount/format executors are traits so the whole validation path stays
//! unit-testable without real devices; [`PlatformMounts`] and
//! [`PlatformFormat`] are the production implementations.

use crate::backend::{BackendError, SystemdBackend, UnitOp};
use crate::logind::{LogindBackend, LogindError, PowerAction};
use nastra_platform::capability::SystemRunner;
use nastra_platform::format::{
    DeviceIdentity, FormatHost, SystemFormatHost, device_identity, format_device,
    is_allowed_format_type, is_system_device, swap_device_names, validate_label,
};
use nastra_platform::mounts::{
    MOUNT_ROOT, DeviceNodeFacts, device_holders, device_node_facts, has_mount_privilege,
    lsblk_device_type, mount_device, mount_root_is_real_dir, mountinfo_has_device,
    mountinfo_submounts, mountpoint_is_symlink, mounted_at, normalize_mount_options,
    read_mountinfo, same_device, umount_at, validate_device, validate_mountpoint,
};
use nastra_platform::power::{CpuPowerUpdate, PowerError, apply_cpu_power};
use nastra_protocol::{
    AgentRequest, ApiError, DeviceFingerprint, ErrorCode, is_valid_unit_name,
};
use std::path::Path;
use std::sync::Arc;
use tracing::{info, warn};

/// Independent facts about a device the agent checks before formatting.
/// Gathered immediately before execution (inside the format lock) so the
/// checks and the wipe see the same device state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceGuard {
    /// The device node exists.
    pub exists: bool,
    /// Kernel device name (`sdb1`), for fingerprint comparison.
    pub name: Option<String>,
    /// Device size in bytes.
    pub size_bytes: u64,
    /// Serial when the device reports one; advisory, never the sole basis.
    pub serial: Option<String>,
    /// The device (or a partition of it) is mounted.
    pub mounted: bool,
    /// The device carries the root filesystem.
    pub system_disk: bool,
    /// The kernel reports the device read-only.
    pub read_only: bool,
    /// The device backs a logical volume (dm/md/crypto holders present).
    pub has_holders: bool,
    /// The device carries an active swap area.
    pub in_swap: bool,
}

impl DeviceGuard {
    /// Compare a plan-time fingerprint against the freshly gathered facts.
    /// Name and size must match; the serial is only compared when both sides
    /// report one (some bridges do not, so it is never the sole basis).
    pub fn fingerprint_mismatch(&self, fingerprint: &DeviceFingerprint) -> Option<String> {
        let name = self.name.as_deref()?;
        if name != fingerprint.name {
            return Some(format!(
                "device identity changed: planned {name:?}, found {:?}",
                fingerprint.name
            ));
        }
        if self.size_bytes != fingerprint.size_bytes {
            return Some(format!(
                "device size changed: planned {}, found {}",
                fingerprint.size_bytes, self.size_bytes
            ));
        }
        if let (Some(planned), Some(actual)) = (&fingerprint.serial, &self.serial) {
            if planned != actual {
                return Some("device serial does not match the plan".to_string());
            }
        }
        None
    }
}

/// Mount/unmount execution. Production uses [`PlatformMounts`]; tests inject
/// a fake so no real `mount` runs.
pub trait MountExecutor: Send + Sync {
    /// Whether the device node exists according to `lsblk`.
    fn device_exists(&self, device: &str) -> Result<bool, String>;
    /// Node identity facts: symlink-resolved canonical path, block-device
    /// confirmation, sysfs major/minor numbers.
    fn device_node(&self, device: &str) -> Result<Option<DeviceNodeFacts>, String>;
    /// `lsblk` type of the device (`disk`, `part`, `lvm`, `crypt`, …).
    fn lsblk_type(&self, device: &str) -> Result<Option<String>, String>;
    /// Whether something is mounted at the mount point (`findmnt`).
    fn is_mounted(&self, mountpoint: &str) -> Result<bool, String>;
    /// The device currently mounted at the mount point, when mounted.
    fn mount_source(&self, mountpoint: &str) -> Result<Option<String>, String>;
    /// Mount points nested below `mountpoint` (submounts).
    fn submounts(&self, mountpoint: &str) -> Result<Vec<String>, String>;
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
    /// Run the umount (plain, never lazy or forced).
    fn umount(&self, mountpoint: &str) -> Result<(), String>;
    /// Post-mount verification: the device is really mounted at the point.
    fn verify_mounted(&self, device: &str, mountpoint: &str) -> Result<bool, String>;
}

/// Block device types the agent is willing to mount.
const MOUNTABLE_LLBLK_TYPES: [&str; 4] = ["disk", "part", "lvm", "crypt"];

/// Production mount executor: util-linux through the platform runner.
#[derive(Debug, Default, Clone, Copy)]
pub struct PlatformMounts;

impl MountExecutor for PlatformMounts {
    fn device_exists(&self, device: &str) -> Result<bool, String> {
        Ok(nastra_platform::mounts::inspect_device(&SystemRunner, device)?.is_some())
    }

    fn device_node(&self, device: &str) -> Result<Option<DeviceNodeFacts>, String> {
        device_node_facts(Path::new("/sys"), device)
    }

    fn lsblk_type(&self, device: &str) -> Result<Option<String>, String> {
        lsblk_device_type(&SystemRunner, device)
    }

    fn is_mounted(&self, mountpoint: &str) -> Result<bool, String> {
        Ok(mounted_at(&SystemRunner, mountpoint)?.is_some())
    }

    fn mount_source(&self, mountpoint: &str) -> Result<Option<String>, String> {
        Ok(mounted_at(&SystemRunner, mountpoint)?.map(|filesystem| filesystem.device))
    }

    fn submounts(&self, mountpoint: &str) -> Result<Vec<String>, String> {
        Ok(mountinfo_submounts(
            &read_mountinfo(Path::new("/proc/self/mountinfo"))?,
            mountpoint,
        ))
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

    fn verify_mounted(&self, device: &str, mountpoint: &str) -> Result<bool, String> {
        let entries = read_mountinfo(Path::new("/proc/self/mountinfo"))?;
        Ok(mountinfo_has_device(&entries, device)
            && entries
                .iter()
                .any(|entry| entry.mountpoint == mountpoint && same_device(&entry.source, device)))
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

/// Production format executor: platform `format_device` plus identity checks
/// against lsblk, sysfs holders, mountinfo and `/proc/swaps`.
#[derive(Debug, Default, Clone, Copy)]
pub struct PlatformFormat;

impl FormatExecutor for PlatformFormat {
    fn guard(&self, device: &str) -> Result<DeviceGuard, String> {
        let identity: Option<DeviceIdentity> =
            device_identity(&SystemRunner, std::path::Path::new("/sys"), device)?;
        let Some(identity) = identity else {
            return Ok(DeviceGuard {
                exists: false,
                name: None,
                size_bytes: 0,
                serial: None,
                mounted: false,
                system_disk: false,
                read_only: false,
                has_holders: false,
                in_swap: false,
            });
        };
        let root_source = SystemFormatHost.root_source();
        let root_source = root_source
            .filter(|source| !source.is_empty())
            .ok_or_else(|| {
                "the root filesystem source could not be determined; refusing to format".to_string()
            })?;
        // TOCTOU guard: re-read mountinfo and swap right before execution.
        let mountinfo = read_mountinfo(Path::new("/proc/self/mountinfo")).unwrap_or_default();
        let mounted = identity.mounted || mountinfo_has_device(&mountinfo, &identity.path);
        let swaps = swap_device_names(Path::new("/proc/swaps"));
        let in_swap = swaps
            .iter()
            .any(|swap| same_device(swap, &identity.path));
        Ok(DeviceGuard {
            exists: true,
            name: Some(identity.name.clone()),
            size_bytes: identity.size_bytes,
            serial: identity.serial.clone(),
            mounted,
            system_disk: is_system_device(&identity.path, Some(&root_source)),
            read_only: identity.read_only == Some(true),
            has_holders: !device_holders(std::path::Path::new("/sys"), &identity.name).is_empty(),
            in_swap,
        })
    }

    fn format(&self, device: &str, fstype: &str, label: Option<&str>) -> Result<(), String> {
        format_device(&SystemRunner, device, fstype, label)
    }
}

/// CPU frequency scaling application. Production writes cpufreq sysfs;
/// tests inject a fake.
pub trait CpuPowerApplier: Send + Sync {
    /// Validate and apply one update; `Err` carries the platform's typed
    /// refusal (invalid / unavailable / failed).
    fn apply(&self, update: &CpuPowerUpdate) -> Result<(), PowerError>;
}

/// Production cpufreq executor: platform `apply_cpu_power` on `/sys`.
#[derive(Debug, Default, Clone, Copy)]
pub struct PlatformCpuPower;

impl CpuPowerApplier for PlatformCpuPower {
    fn apply(&self, update: &CpuPowerUpdate) -> Result<(), PowerError> {
        apply_cpu_power(Path::new("/sys"), update).map(|_| ())
    }
}

/// Disk-standby control: the watcher policy (shared with the background
/// watcher task) and immediate per-disk standby.
pub trait DiskControl: Send + Sync {
    /// Update the watcher policy; the watcher picks it up on its next tick.
    fn set_policy(&self, enabled: bool, idle_minutes: u32) -> Result<(), String>;
    /// Put one rotational disk into standby immediately.
    fn sleep(&self, device: &str) -> Result<(), String>;
}

/// A file worker task: constrained description, never a command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileWorkerTask {
    /// Canonicalized source path (inside an allowed dir).
    pub source: std::path::PathBuf,
    /// Canonicalized target path (inside an allowed dir).
    pub target: std::path::PathBuf,
    /// `copy` or `move`.
    pub mode: String,
    /// `fail`, `overwrite` or `rename`.
    pub conflict: String,
    /// The non-root UID the worker drops to (resolved by the launcher).
    pub run_as_uid: u32,
}

/// Controlled `nastra-files` worker launches.
pub trait FileWorkerLauncher: Send + Sync {
    /// Run one worker to completion, returning the worker's failure reason.
    fn run(&self, task: &FileWorkerTask) -> Result<(), String>;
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

/// A sysfs value token (governor name, energy-performance preference):
/// alphanumeric with `-`/`_`, at most 32 characters.
fn is_safe_sysfs_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 32
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Disk-standby idle range (mirrors the web-side policy bounds).
pub const MIN_IDLE_MINUTES: u32 = 1;
pub const MAX_IDLE_MINUTES: u32 = 24 * 60;

/// Structured error for a refused parameter.
fn invalid(message: impl Into<String>) -> ApiError {
    ApiError::new(ErrorCode::InvalidRequest, message)
}

/// Independently validate one request's parameters. The agent does not trust
/// the caller's plan: every constraint is re-checked here. IO-backed checks
/// (device existence, rotational disks) happen in [`execute`], not here.
pub fn validate(request: &AgentRequest) -> Result<(), ApiError> {
    match request {
        AgentRequest::ListUnits | AgentRequest::Capabilities => Ok(()),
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
            // reach `mount -o` even if the caller sent something odd. The
            // whitelist carries no bind/rbind/remount/move/loop/offset/
            // sizelimit tokens — block-device mounts only.
            normalize_mount_options(options).map_err(invalid)?;
            Ok(())
        }
        AgentRequest::Unmount { mountpoint, device } => {
            validate_mountpoint(mountpoint).map_err(invalid)?;
            if let Some(device) = device {
                validate_device(device).map_err(invalid)?;
            }
            Ok(())
        }
        AgentRequest::Format {
            device,
            fstype,
            label,
            ..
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
        AgentRequest::ApplyCpuPower {
            governor,
            energy_performance_preference,
            min_freq_khz,
            max_freq_khz,
            boost,
        } => {
            if governor.is_none()
                && min_freq_khz.is_none()
                && max_freq_khz.is_none()
                && energy_performance_preference.is_none()
                && boost.is_none()
            {
                return Err(invalid(
                    "at least one of governor, min_freq_khz, max_freq_khz, energy_performance_preference or boost is required",
                ));
            }
            if let Some(governor) = governor {
                if !is_safe_sysfs_token(governor) {
                    return Err(invalid(format!("invalid governor: {governor}")));
                }
            }
            if let Some(epp) = energy_performance_preference {
                if !is_safe_sysfs_token(epp) {
                    return Err(invalid(format!("invalid energy_performance_preference: {epp}")));
                }
            }
            Ok(())
        }
        AgentRequest::SetDiskSleep { idle_minutes, .. } => {
            if !(MIN_IDLE_MINUTES..=MAX_IDLE_MINUTES).contains(idle_minutes) {
                return Err(invalid(format!(
                    "idle_minutes must be between {MIN_IDLE_MINUTES} and {MAX_IDLE_MINUTES}"
                )));
            }
            Ok(())
        }
        AgentRequest::SleepDisk { device } => {
            validate_device(device).map_err(invalid)?;
            let name = device.rsplit('/').next().unwrap_or(device);
            if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric()) {
                return Err(invalid(format!("invalid disk device: {device}")));
            }
            Ok(())
        }
        AgentRequest::RunFileWorker {
            source,
            target,
            mode,
            conflict,
            run_as_uid,
        } => {
            for path in [source, target] {
                if path.is_empty() || path.contains("..") || !path.starts_with('/') {
                    return Err(invalid(format!("invalid path: {path}")));
                }
            }
            if mode != "copy" && mode != "move" {
                return Err(invalid(format!("unknown mode: {mode}")));
            }
            if conflict != "fail" && conflict != "overwrite" && conflict != "rename" {
                return Err(invalid(format!("unknown conflict policy: {conflict}")));
            }
            // Root is never a worker identity; the launcher additionally
            // resolves the UID against the system user database.
            if *run_as_uid == Some(0) {
                return Err(invalid("file workers must not run as root"));
            }
            Ok(())
        }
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
    /// cpufreq executor.
    pub cpu_power: Arc<dyn CpuPowerApplier>,
    /// Disk-standby watcher policy and immediate standby.
    pub disks: Arc<dyn DiskControl>,
    /// Controlled `nastra-files` worker launcher.
    pub workers: Arc<dyn FileWorkerLauncher>,
    /// Serializes format operations so two concurrent formats of the same or
    /// overlapping devices cannot interleave guard checks and wipes.
    pub format_lock: Arc<tokio::sync::Mutex<()>>,
}

/// Map a mount/format executor failure onto an [`ApiError`].
fn executor_error(error: String) -> ApiError {
    ApiError::new(ErrorCode::Internal, error)
}

/// Map a cpufreq [`PowerError`] onto an [`ApiError`].
fn power_error(error: PowerError) -> ApiError {
    match error {
        PowerError::Invalid(message) => invalid(message),
        PowerError::Unavailable(message) => ApiError::new(ErrorCode::Unsupported, message),
        PowerError::Failed(message) => executor_error(message),
    }
}

/// Read-only capability payload: which privileged operations this agent can
/// actually perform. `nastra-web` asks this instead of reading its own
/// (unprivileged) process capabilities.
fn capabilities_payload() -> serde_json::Value {
    let privileged = has_mount_privilege();
    serde_json::json!({
        "mount": privileged,
        "format": privileged,
        "cpu_power": privileged,
        "disk_sleep": privileged,
        "file_workers": true,
    })
}

/// Validate and execute one agent request, producing the audit line.
///
/// `request_id` and `caller_uid` come from the framed envelope and the peer
/// credentials; both land in the audit log together with the failure phase.
/// Read-only operations return the result payload; everything else returns
/// `None`.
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
            phase = "validation",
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
            phase = "execution",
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
        AgentRequest::Capabilities => Ok(Some(capabilities_payload())),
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
            // Mount-point escape guards: the mount root must be a real
            // directory and the target must never be a symlink.
            if !mount_root_is_real_dir(MOUNT_ROOT) {
                return Err(invalid(format!(
                    "{MOUNT_ROOT} is not a real directory; refusing to mount"
                )));
            }
            if mountpoint_is_symlink(mountpoint).map_err(executor_error)? {
                return Err(invalid(format!(
                    "{mountpoint} is a symlink; refusing to mount over it"
                )));
            }
            // Device identity: real block device, not just a /dev/ prefix.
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
            let node = exec
                .mounts
                .device_node(device)
                .map_err(executor_error)?
                .ok_or_else(|| {
                    executor_error(format!("device {device} could not be identified"))
                })?;
            if !node.is_block_device {
                return Err(invalid(format!("{device} is not a block device")));
            }
            let lsblk_type = exec
                .mounts
                .lsblk_type(&node.canonical)
                .map_err(executor_error)?;
            match lsblk_type.as_deref() {
                Some(kind) if MOUNTABLE_LLBLK_TYPES.contains(&kind) => {}
                Some(kind) => {
                    return Err(invalid(format!(
                        "device type {kind:?} cannot be mounted by Nastra"
                    )));
                }
                None => {
                    return Err(invalid(format!(
                        "device {device} is not listed by lsblk; refusing to mount"
                    )));
                }
            }
            let options = normalize_mount_options(options).map_err(invalid)?;
            exec.mounts
                .ensure_mount_dir(mountpoint)
                .map_err(executor_error)?;
            exec.mounts
                .mount(device, mountpoint, fstype, &options)
                .map_err(executor_error)?;
            // Post-mount verification against mountinfo: the device must
            // really be mounted at the point now.
            if !exec
                .mounts
                .verify_mounted(device, mountpoint)
                .map_err(executor_error)?
            {
                return Err(executor_error(format!(
                    "mount of {device} at {mountpoint} could not be verified"
                )));
            }
            Ok(None)
        }
        AgentRequest::Unmount { mountpoint, device } => {
            match exec.mounts.is_mounted(mountpoint) {
                Ok(false) => {
                    return Err(invalid(format!("{mountpoint} is not mounted")));
                }
                Ok(true) => {}
                Err(reason) => return Err(executor_error(reason)),
            }
            // The current mount must correspond to the device the plan
            // expected; a re-purposed mount point is refused.
            if let Some(device) = device {
                let source = exec
                    .mounts
                    .mount_source(mountpoint)
                    .map_err(executor_error)?;
                match source {
                    None => {
                        return Err(invalid(format!("{mountpoint} is not mounted")));
                    }
                    Some(source) if !same_device(&source, device) => {
                        return Err(invalid(format!(
                            "{mountpoint} now carries {source}, not the planned {device}"
                        )));
                    }
                    Some(_) => {}
                }
            }
            // Submounts make a plain umount impossible; refuse instead of
            // reaching for lazy/forced detach.
            let submounts = exec
                .mounts
                .submounts(mountpoint)
                .map_err(executor_error)?;
            if !submounts.is_empty() {
                return Err(invalid(format!(
                    "{mountpoint} has submounts ({})",
                    submounts.join(", ")
                )));
            }
            exec.mounts.umount(mountpoint).map_err(executor_error)?;
            Ok(None)
        }
        AgentRequest::Format {
            device,
            fstype,
            label,
            fingerprint,
        } => {
            // Serialize format operations: guard checks and the wipe of one
            // device cannot interleave with another format in flight.
            let _serial = exec.format_lock.lock().await;
            // Independent guard, gathered inside the lock: mounted,
            // system-disk, read-only, holder and swap devices are refused
            // even if the caller's plan said otherwise.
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
            if guard.has_holders {
                return Err(invalid(format!(
                    "{device} backs a logical volume (device-mapper/RAID/crypto holders); refusing to format"
                )));
            }
            if guard.in_swap {
                return Err(invalid(format!("{device} carries an active swap area")));
            }
            // Device fingerprint: the plan-time identity is re-verified so a
            // renumbered device (`/dev/sdb` → `/dev/sdc`) is never wiped.
            if let Some(fingerprint) = fingerprint {
                if let Some(mismatch) = guard.fingerprint_mismatch(fingerprint) {
                    return Err(invalid(format!(
                        "device identity check failed for {device}: {mismatch}"
                    )));
                }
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
        AgentRequest::ApplyCpuPower {
            governor,
            min_freq_khz,
            max_freq_khz,
            energy_performance_preference,
            boost,
        } => {
            let update = CpuPowerUpdate {
                governor: governor.clone(),
                min_freq_khz: *min_freq_khz,
                max_freq_khz: *max_freq_khz,
                energy_performance_preference: energy_performance_preference.clone(),
                boost: *boost,
            };
            exec.cpu_power.apply(&update).map_err(power_error)?;
            Ok(None)
        }
        AgentRequest::SetDiskSleep {
            enabled,
            idle_minutes,
        } => {
            exec.disks
                .set_policy(*enabled, *idle_minutes)
                .map_err(executor_error)?;
            Ok(None)
        }
        AgentRequest::SleepDisk { device } => {
            exec.disks.sleep(device).map_err(executor_error)?;
            Ok(None)
        }
        AgentRequest::RunFileWorker {
            source,
            target,
            mode,
            conflict,
            run_as_uid,
        } => {
            let uid = run_as_uid
                .ok_or_else(|| invalid("file workers require a resolved run-as UID"))?;
            let task = FileWorkerTask {
                source: std::path::PathBuf::from(source),
                target: std::path::PathBuf::from(target),
                mode: mode.clone(),
                conflict: conflict.clone(),
                run_as_uid: uid,
            };
            exec.workers.run(&task).map_err(executor_error)?;
            Ok(None)
        }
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
        verified: std::sync::atomic::AtomicBool,
        mount_source: std::sync::Mutex<Option<String>>,
        submounts: std::sync::Mutex<Vec<String>>,
        calls: std::sync::Mutex<Vec<String>>,
    }

    impl FakeMounts {
        fn new() -> Self {
            Self::default()
        }
    }

    impl MountExecutor for FakeMounts {
        fn device_exists(&self, _device: &str) -> Result<bool, String> {
            Ok(self.device_exists.load(std::sync::atomic::Ordering::SeqCst))
        }
        fn device_node(&self, device: &str) -> Result<Option<DeviceNodeFacts>, String> {
            Ok(Some(DeviceNodeFacts {
                canonical: device.to_string(),
                is_block_device: true,
                major: Some(8),
                minor: Some(17),
                lsblk_type: None,
            }))
        }
        fn lsblk_type(&self, _device: &str) -> Result<Option<String>, String> {
            Ok(Some("part".to_string()))
        }
        fn is_mounted(&self, _mountpoint: &str) -> Result<bool, String> {
            Ok(self.mounted.load(std::sync::atomic::Ordering::SeqCst))
        }
        fn mount_source(&self, _mountpoint: &str) -> Result<Option<String>, String> {
            Ok(self.mount_source.lock().unwrap().clone())
        }
        fn submounts(&self, _mountpoint: &str) -> Result<Vec<String>, String> {
            Ok(self.submounts.lock().unwrap().clone())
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
        fn verify_mounted(&self, _device: &str, _mountpoint: &str) -> Result<bool, String> {
            Ok(self.verified.load(std::sync::atomic::Ordering::SeqCst))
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
            Ok(self.guard.clone())
        }
        fn format(&self, device: &str, fstype: &str, label: Option<&str>) -> Result<(), String> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("format {device} {fstype} {label:?}"));
            Ok(())
        }
    }

    /// Fake cpufreq executor recording updates.
    #[derive(Debug, Default)]
    struct FakeCpu {
        updates: std::sync::Mutex<Vec<CpuPowerUpdate>>,
        refusal: Option<PowerError>,
    }

    impl CpuPowerApplier for FakeCpu {
        fn apply(&self, update: &CpuPowerUpdate) -> Result<(), PowerError> {
            if let Some(refusal) = &self.refusal {
                return Err(refusal.clone());
            }
            self.updates.lock().unwrap().push(update.clone());
            Ok(())
        }
    }

    /// Fake disk control recording policy and standby calls.
    #[derive(Debug, Default)]
    struct FakeDisks {
        policy: std::sync::Mutex<Option<(bool, u32)>>,
        slept: std::sync::Mutex<Vec<String>>,
    }

    impl DiskControl for FakeDisks {
        fn set_policy(&self, enabled: bool, idle_minutes: u32) -> Result<(), String> {
            *self.policy.lock().unwrap() = Some((enabled, idle_minutes));
            Ok(())
        }
        fn sleep(&self, device: &str) -> Result<(), String> {
            self.slept.lock().unwrap().push(device.to_string());
            Ok(())
        }
    }

    /// Fake file worker launcher recording tasks.
    #[derive(Debug, Default)]
    struct FakeWorkers {
        tasks: std::sync::Mutex<Vec<FileWorkerTask>>,
    }

    impl FileWorkerLauncher for FakeWorkers {
        fn run(&self, task: &FileWorkerTask) -> Result<(), String> {
            self.tasks.lock().unwrap().push(task.clone());
            Ok(())
        }
    }

    fn ok_guard() -> DeviceGuard {
        DeviceGuard {
            exists: true,
            name: Some("sdb1".to_string()),
            size_bytes: 2_000_000_000_000,
            serial: Some("BBB222".to_string()),
            mounted: false,
            system_disk: false,
            read_only: false,
            has_holders: false,
            in_swap: false,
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
            cpu_power: Arc::new(FakeCpu::default()) as Arc<dyn CpuPowerApplier>,
            disks: Arc::new(FakeDisks::default()) as Arc<dyn DiskControl>,
            workers: Arc::new(FakeWorkers::default()) as Arc<dyn FileWorkerLauncher>,
            format_lock: Arc::new(tokio::sync::Mutex::new(())),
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
        let exec = exec_with(FakeMounts::new(), FakeFormats::new(ok_guard()));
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
        let exec = exec_with(FakeMounts::new(), FakeFormats::new(ok_guard()));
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
    async fn capabilities_report_the_agents_own_privileges() {
        let exec = exec_with(FakeMounts::new(), FakeFormats::new(ok_guard()));
        let data = run_case(&exec, &AgentRequest::Capabilities)
            .await
            .unwrap()
            .expect("capability payload");
        assert!(data["mount"].is_boolean());
        assert!(data["file_workers"].is_boolean());
    }

    #[tokio::test]
    async fn mount_validates_device_mountpoint_and_options() {
        let exec = exec_with(FakeMounts::new(), FakeFormats::new(ok_guard()));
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
        // Options outside the whitelist are refused (bind/loop et al. never
        // make it through normalize_mount_options).
        for option in ["uid=0", "bind", "loop", "offset=4096"] {
            let err = run_case(
                &exec,
                &AgentRequest::Mount {
                    device: "/dev/sdb1".into(),
                    mountpoint: "/mnt/data".into(),
                    fstype: "ext4".into(),
                    options: vec![option.into()],
                },
            )
            .await
            .unwrap_err();
            assert_eq!(err.code, ErrorCode::InvalidRequest, "{option}");
        }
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
        let mounts = Arc::new(FakeMounts::new());
        let exec = exec_for(Arc::clone(&mounts), Arc::new(FakeFormats::new(ok_guard())));
        let request = AgentRequest::Mount {
            device: "/dev/sdb1".into(),
            mountpoint: "/mnt/data".into(),
            fstype: "ext4".into(),
            options: vec!["ro".into()],
        };
        let err = run_case(&exec, &request).await.unwrap_err();
        assert_eq!(err.code, ErrorCode::FileNotFound);

        // Flip the fake through the shared Arc; verification must also pass.
        mounts
            .device_exists
            .store(true, std::sync::atomic::Ordering::SeqCst);
        mounts
            .verified
            .store(true, std::sync::atomic::Ordering::SeqCst);
        run_case(&exec, &request).await.unwrap();
        let calls = mounts.calls.lock().unwrap().clone();
        assert_eq!(
            calls,
            vec!["mkdir /mnt/data", "mount /dev/sdb1 /mnt/data ext4 ro"]
        );
    }

    #[tokio::test]
    async fn mount_refuses_unverified_post_mount_state() {
        let mounts = Arc::new(FakeMounts::new());
        mounts
            .device_exists
            .store(true, std::sync::atomic::Ordering::SeqCst);
        // verified stays false: the mount ran but mountinfo does not confirm it.
        let exec = exec_for(Arc::clone(&mounts), Arc::new(FakeFormats::new(ok_guard())));
        let err = run_case(
            &exec,
            &AgentRequest::Mount {
                device: "/dev/sdb1".into(),
                mountpoint: "/mnt/data".into(),
                fstype: "ext4".into(),
                options: vec![],
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::Internal);
        assert!(err.message.contains("could not be verified"));
    }

    #[tokio::test]
    async fn mount_refuses_non_block_devices() {
        struct FileOnlyMounts;
        impl MountExecutor for FileOnlyMounts {
            fn device_exists(&self, _device: &str) -> Result<bool, String> {
                Ok(true)
            }
            fn device_node(&self, device: &str) -> Result<Option<DeviceNodeFacts>, String> {
                Ok(Some(DeviceNodeFacts {
                    canonical: device.to_string(),
                    is_block_device: false,
                    major: None,
                    minor: None,
                    lsblk_type: None,
                }))
            }
            fn lsblk_type(&self, _device: &str) -> Result<Option<String>, String> {
                Ok(None)
            }
            fn is_mounted(&self, _mountpoint: &str) -> Result<bool, String> {
                Ok(false)
            }
            fn mount_source(&self, _mountpoint: &str) -> Result<Option<String>, String> {
                Ok(None)
            }
            fn submounts(&self, _mountpoint: &str) -> Result<Vec<String>, String> {
                Ok(Vec::new())
            }
            fn ensure_mount_dir(&self, _mountpoint: &str) -> Result<(), String> {
                Ok(())
            }
            fn mount(
                &self,
                _device: &str,
                _mountpoint: &str,
                _fstype: &str,
                _options: &[String],
            ) -> Result<(), String> {
                panic!("must not mount a non-block device");
            }
            fn umount(&self, _mountpoint: &str) -> Result<(), String> {
                Ok(())
            }
            fn verify_mounted(&self, _device: &str, _mountpoint: &str) -> Result<bool, String> {
                Ok(false)
            }
        }
        let exec = AgentExec {
            systemd: Arc::new(MockBackend::with_units(Vec::<&str>::new())),
            logind: Arc::new(MockLogindBackend::new()),
            mounts: Arc::new(FileOnlyMounts) as Arc<dyn MountExecutor>,
            formats: Arc::new(FakeFormats::new(ok_guard())) as Arc<dyn FormatExecutor>,
            cpu_power: Arc::new(FakeCpu::default()) as Arc<dyn CpuPowerApplier>,
            disks: Arc::new(FakeDisks::default()) as Arc<dyn DiskControl>,
            workers: Arc::new(FakeWorkers::default()) as Arc<dyn FileWorkerLauncher>,
            format_lock: Arc::new(tokio::sync::Mutex::new(())),
        };
        let err = run_case(
            &exec,
            &AgentRequest::Mount {
                device: "/dev/sdb1".into(),
                mountpoint: "/mnt/data".into(),
                fstype: "ext4".into(),
                options: vec![],
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidRequest);
        assert!(err.message.contains("not a block device"));
    }

    #[tokio::test]
    async fn unmount_refuses_unmounted_points() {
        let mounts = Arc::new(FakeMounts::new());
        let exec = exec_for(Arc::clone(&mounts), Arc::new(FakeFormats::new(ok_guard())));
        let err = run_case(
            &exec,
            &AgentRequest::Unmount {
                mountpoint: "/mnt/data".into(),
                device: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidRequest);
        mounts
            .mounted
            .store(true, std::sync::atomic::Ordering::SeqCst);
        *mounts.mount_source.lock().unwrap() = Some("/dev/sdb1".to_string());
        run_case(
            &exec,
            &AgentRequest::Unmount {
                mountpoint: "/mnt/data".into(),
                device: Some("/dev/sdb1".into()),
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
    async fn unmount_refuses_wrong_device_and_submounts() {
        let mounts = Arc::new(FakeMounts::new());
        mounts
            .mounted
            .store(true, std::sync::atomic::Ordering::SeqCst);
        *mounts.mount_source.lock().unwrap() = Some("/dev/sdc1".to_string());
        let exec = exec_for(Arc::clone(&mounts), Arc::new(FakeFormats::new(ok_guard())));
        let err = run_case(
            &exec,
            &AgentRequest::Unmount {
                mountpoint: "/mnt/data".into(),
                device: Some("/dev/sdb1".into()),
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidRequest);
        assert!(err.message.contains("now carries"));

        // Right device but a submount: still refused (no lazy/force fallback).
        *mounts.mount_source.lock().unwrap() = Some("/dev/sdb1".to_string());
        mounts
            .submounts
            .lock()
            .unwrap()
            .push("/mnt/data/docker".to_string());
        let err = run_case(
            &exec,
            &AgentRequest::Unmount {
                mountpoint: "/mnt/data".into(),
                device: Some("/dev/sdb1".into()),
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidRequest);
        assert!(err.message.contains("submounts"));
        assert!(mounts.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn format_refuses_system_disk_mounted_readonly_holders_and_swap() {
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
            DeviceGuard {
                has_holders: true,
                ..ok_guard()
            },
            DeviceGuard {
                in_swap: true,
                ..ok_guard()
            },
        ] {
            let formats = Arc::new(FakeFormats::new(guard));
            let exec = exec_for(FakeMounts::new().into(), Arc::clone(&formats));
            let err = run_case(
                &exec,
                &AgentRequest::Format {
                    device: "/dev/sdb1".into(),
                    fstype: "ext4".into(),
                    label: None,
                    fingerprint: None,
                },
            )
            .await
            .unwrap_err();
            assert_eq!(err.code, ErrorCode::InvalidRequest);
            assert!(formats.calls.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn format_refuses_fingerprint_mismatch_and_accepts_matches() {
        let formats = Arc::new(FakeFormats::new(ok_guard()));
        let exec = exec_for(FakeMounts::new().into(), Arc::clone(&formats));
        // Renumbered device: the plan named sda1, the device is now sdb1.
        let err = run_case(
            &exec,
            &AgentRequest::Format {
                device: "/dev/sdb1".into(),
                fstype: "ext4".into(),
                label: None,
                fingerprint: Some(DeviceFingerprint {
                    name: "sda1".into(),
                    size_bytes: 2_000_000_000_000,
                    serial: Some("BBB222".into()),
                }),
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidRequest);
        // Size changed.
        let err = run_case(
            &exec,
            &AgentRequest::Format {
                device: "/dev/sdb1".into(),
                fstype: "ext4".into(),
                label: None,
                fingerprint: Some(DeviceFingerprint {
                    name: "sdb1".into(),
                    size_bytes: 1_000_000_000_000,
                    serial: None,
                }),
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidRequest);
        assert!(formats.calls.lock().unwrap().is_empty());
        // Match (serial omitted is fine — serial is advisory).
        run_case(
            &exec,
            &AgentRequest::Format {
                device: "/dev/sdb1".into(),
                fstype: "ext4".into(),
                label: None,
                fingerprint: Some(DeviceFingerprint {
                    name: "sdb1".into(),
                    size_bytes: 2_000_000_000_000,
                    serial: None,
                }),
            },
        )
        .await
        .unwrap();
        assert_eq!(
            formats.calls.lock().unwrap().as_slice(),
            ["format /dev/sdb1 ext4 None"]
        );
    }

    #[tokio::test]
    async fn format_validates_fstype_and_label_and_executes() {
        let formats = Arc::new(FakeFormats::new(ok_guard()));
        let exec = exec_for(FakeMounts::new().into(), Arc::clone(&formats));
        let err = run_case(
            &exec,
            &AgentRequest::Format {
                device: "/dev/sdb1".into(),
                fstype: "ntfs".into(),
                label: None,
                fingerprint: None,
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
                fingerprint: None,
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
                fingerprint: None,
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
        let exec = exec_with(FakeMounts::new(), FakeFormats::new(ok_guard()));
        run_case(&exec, &AgentRequest::Reboot).await.unwrap();
        run_case(&exec, &AgentRequest::Shutdown).await.unwrap();
        assert_eq!(
            exec.logind.executed(),
            vec![PowerAction::Reboot, PowerAction::PowerOff]
        );
    }

    #[tokio::test]
    async fn cpu_power_updates_go_through_the_applier() {
        let exec = exec_with(FakeMounts::new(), FakeFormats::new(ok_guard()));
        // Empty update is refused before the applier runs.
        let err = run_case(&exec, &AgentRequest::ApplyCpuPower {
            governor: None,
            min_freq_khz: None,
            max_freq_khz: None,
            energy_performance_preference: None,
            boost: None,
        })
        .await
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidRequest);
        run_case(
            &exec,
            &AgentRequest::ApplyCpuPower {
                governor: Some("powersave".into()),
                min_freq_khz: Some(800_000),
                max_freq_khz: None,
                energy_performance_preference: None,
                boost: Some(false),
            },
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn disk_sleep_policy_and_standby_go_through_disk_control() {
        let exec = exec_with(FakeMounts::new(), FakeFormats::new(ok_guard()));
        let err = run_case(
            &exec,
            &AgentRequest::SetDiskSleep {
                enabled: true,
                idle_minutes: 0,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidRequest);
        run_case(
            &exec,
            &AgentRequest::SetDiskSleep {
                enabled: true,
                idle_minutes: 30,
            },
        )
        .await
        .unwrap();
        run_case(&exec, &AgentRequest::SleepDisk {
            device: "/dev/sda".into(),
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn file_workers_require_non_root_uid_and_record_tasks() {
        let exec = exec_with(FakeMounts::new(), FakeFormats::new(ok_guard()));
        // Root is never a worker identity.
        let err = run_case(
            &exec,
            &AgentRequest::RunFileWorker {
                source: "/srv/data/a".into(),
                target: "/srv/media/b".into(),
                mode: "copy".into(),
                conflict: "fail".into(),
                run_as_uid: Some(0),
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidRequest);
        run_case(
            &exec,
            &AgentRequest::RunFileWorker {
                source: "/srv/data/a".into(),
                target: "/srv/media/b".into(),
                mode: "copy".into(),
                conflict: "fail".into(),
                run_as_uid: Some(1000),
            },
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn read_operations_return_payloads() {
        let exec = exec_with(FakeMounts::new(), FakeFormats::new(ok_guard()));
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

    #[test]
    fn fingerprint_mismatch_detection() {
        let guard = ok_guard();
        let matching = DeviceFingerprint {
            name: "sdb1".into(),
            size_bytes: 2_000_000_000_000,
            serial: Some("BBB222".into()),
        };
        assert!(guard.fingerprint_mismatch(&matching).is_none());
        let renamed = DeviceFingerprint {
            name: "sdc1".into(),
            ..matching.clone()
        };
        assert!(guard.fingerprint_mismatch(&renamed).is_some());
        // Serial mismatch matters only when both sides report one.
        let wrong_serial = DeviceFingerprint {
            serial: Some("XXX999".into()),
            ..matching
        };
        assert!(guard.fingerprint_mismatch(&wrong_serial).is_some());
    }
}