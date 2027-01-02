//! Power management probes: CPU frequency scaling (cpufreq sysfs, the kernel
//! interface behind `cpupower`), disk standby / spin-down (`smartctl`), and
//! the safe reboot/shutdown capability and checklist probes.
//!
//! CPU reads and writes go straight to `/sys/devices/system/cpu/cpufreq`
//! because the kernel exposes the same files `cpupower` uses and this works
//! without the linux-tools package installed. Disk standby state uses
//! `smartctl -n standby` so checking a sleeping disk never spins it up, and
//! spin-down uses `smartctl -s standby,now`.
//!
//! The reboot/shutdown probes only *observe* the host (target units loaded,
//! logind active, running sync tasks, temporary mounts, share clients,
//! queued systemd jobs, login sessions, `reboot-required`); executing a
//! reboot or shutdown goes through logind over D-Bus in `nastra-agent`,
//! never through a shell (`docs/api.md` "安全重启与关机").

use crate::capability::{CommandOutput, CommandRunner};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Upper bound for one power control command (smartctl can be slow on
/// spun-down disks).
pub const POWER_COMMAND_TIMEOUT: Duration = Duration::from_secs(10);

/// Errors applying a power setting. Mapped onto API errors by the router.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PowerError {
    /// The host does not expose the interface (no cpufreq, no boost control).
    Unavailable(String),
    /// The request was invalid (unknown governor, frequency out of range).
    Invalid(String),
    /// Writing the setting failed (permissions, kernel rejected the value).
    Failed(String),
}

impl fmt::Display for PowerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(message) | Self::Invalid(message) | Self::Failed(message) => {
                write!(f, "{message}")
            }
        }
    }
}

impl std::error::Error for PowerError {}

// --- CPU frequency scaling ------------------------------------------------

/// One cpufreq policy (a group of CPUs sharing clock/voltage settings).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CpuFrequencyPolicy {
    /// Kernel policy directory name, e.g. `policy0`.
    pub policy: String,
    /// CPUs governed by this policy.
    pub cpus: Vec<u32>,
    pub governor: String,
    pub available_governors: Vec<String>,
    /// Last sampled frequency in kHz.
    pub current_freq_khz: u64,
    pub min_freq_khz: u64,
    pub max_freq_khz: u64,
    pub hw_min_freq_khz: u64,
    pub hw_max_freq_khz: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub available_frequencies_khz: Option<Vec<u64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub energy_performance_preference: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub available_epp: Option<Vec<String>>,
}

/// `GET /api/v1/system/cpupower` payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CpuPowerInfo {
    pub available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scaling_driver: Option<String>,
    /// Turbo / boost enabled state when the host exposes a control file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub boost: Option<bool>,
    pub policies: Vec<CpuFrequencyPolicy>,
}

/// `PUT /api/v1/system/cpupower` body: every field optional, at least one
/// required. Applies uniformly to every policy.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CpuPowerUpdate {
    #[serde(default)]
    pub governor: Option<String>,
    #[serde(default)]
    pub min_freq_khz: Option<u64>,
    #[serde(default)]
    pub max_freq_khz: Option<u64>,
    #[serde(default)]
    pub energy_performance_preference: Option<String>,
    #[serde(default)]
    pub boost: Option<bool>,
}

/// Power profile preset — a named combination of CPU settings.
/// Stored in settings table under `power.profile`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PowerProfile {
    /// Maximum performance: performance governor, max freq, boost on.
    Performance,
    /// Balanced: schedutil/ondemand governor, wide freq range, boost on.
    Balanced,
    /// Power saving: powersave governor, low max freq, boost off.
    PowerSave,
}

impl PowerProfile {
    /// All known profiles in display order.
    pub const ALL: [PowerProfile; 3] = [
        PowerProfile::Performance,
        PowerProfile::Balanced,
        PowerProfile::PowerSave,
    ];

    /// Human-readable label.
    pub fn label(self) -> &'static str {
        match self {
            PowerProfile::Performance => "性能优先",
            PowerProfile::Balanced => "平衡",
            PowerProfile::PowerSave => "省电",
        }
    }

    /// Machine-readable key.
    pub fn key(self) -> &'static str {
        match self {
            PowerProfile::Performance => "performance",
            PowerProfile::Balanced => "balanced",
            PowerProfile::PowerSave => "powersave",
        }
    }

    /// Parse from key string.
    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "performance" => Some(PowerProfile::Performance),
            "balanced" => Some(PowerProfile::Balanced),
            "powersave" => Some(PowerProfile::PowerSave),
            _ => None,
        }
    }

    /// Convert this profile into a CpuPowerUpdate for application.
    pub fn to_update(self, info: &CpuPowerInfo) -> CpuPowerUpdate {
        match self {
            PowerProfile::Performance => {
                let max_freq = info
                    .policies
                    .iter()
                    .map(|p| p.hw_max_freq_khz)
                    .max()
                    .unwrap_or(0);
                CpuPowerUpdate {
                    governor: Some("performance".to_string()),
                    max_freq_khz: Some(max_freq),
                    min_freq_khz: None,
                    energy_performance_preference: Some("performance".to_string()),
                    boost: Some(true),
                }
            }
            PowerProfile::Balanced => {
                // Use schedutil if available, else ondemand
                let gov = if info
                    .policies
                    .iter()
                    .any(|p| p.available_governors.contains(&"schedutil".to_string()))
                {
                    "schedutil"
                } else {
                    "ondemand"
                };
                CpuPowerUpdate {
                    governor: Some(gov.to_string()),
                    max_freq_khz: None,
                    min_freq_khz: None,
                    energy_performance_preference: Some("balance_performance".to_string()),
                    boost: Some(true),
                }
            }
            PowerProfile::PowerSave => {
                let min_freq = info
                    .policies
                    .iter()
                    .map(|p| p.hw_min_freq_khz)
                    .min()
                    .unwrap_or(0);
                CpuPowerUpdate {
                    governor: Some("powersave".to_string()),
                    min_freq_khz: Some(min_freq),
                    max_freq_khz: None,
                    energy_performance_preference: Some("power".to_string()),
                    boost: Some(false),
                }
            }
        }
    }
}

/// Settings key for the active power profile.
pub const POWER_PROFILE_SETTING_KEY: &str = "power.profile";

fn read_trim(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn read_u64(path: &Path) -> Option<u64> {
    read_trim(path)?.parse().ok()
}

fn read_list_u32(path: &Path) -> Option<Vec<u32>> {
    let raw = read_trim(path)?;
    let values: Vec<u32> = raw
        .split_whitespace()
        .filter_map(|part| part.parse().ok())
        .collect();
    (!values.is_empty()).then_some(values)
}

fn read_list_u64(path: &Path) -> Option<Vec<u64>> {
    let raw = read_trim(path)?;
    let values: Vec<u64> = raw
        .split_whitespace()
        .filter_map(|part| part.parse().ok())
        .collect();
    (!values.is_empty()).then_some(values)
}

fn read_list_strings(path: &Path) -> Option<Vec<String>> {
    let raw = read_trim(path)?;
    let values: Vec<String> = raw.split_whitespace().map(str::to_string).collect();
    (!values.is_empty()).then_some(values)
}

fn policy_number(name: &str) -> Option<u32> {
    name.strip_prefix("policy")?.parse().ok()
}

fn cpu_base(sys_root: &Path) -> PathBuf {
    sys_root.join("devices/system/cpu")
}

fn cpu_cpufreq_dir(sys_root: &Path) -> PathBuf {
    cpu_base(sys_root).join("cpufreq")
}

fn cpu_policy_dir(sys_root: &Path, policy: &str) -> PathBuf {
    cpu_cpufreq_dir(sys_root).join(policy)
}

fn read_cpu_policy(dir: &Path, name: &str) -> Option<CpuFrequencyPolicy> {
    let governor = read_trim(&dir.join("scaling_governor"))?;
    let available_governors = read_list_strings(&dir.join("scaling_available_governors"))
        .unwrap_or_else(|| vec![governor.clone()]);
    let cpus = read_list_u32(&dir.join("related_cpus"))
        .or_else(|| read_list_u32(&dir.join("affected_cpus")))
        .or_else(|| policy_number(name).map(|n| vec![n]))
        .unwrap_or_default();
    let min_freq_khz = read_u64(&dir.join("scaling_min_freq")).unwrap_or(0);
    let max_freq_khz = read_u64(&dir.join("scaling_max_freq")).unwrap_or(0);
    let hw_min_freq_khz = read_u64(&dir.join("cpuinfo_min_freq")).unwrap_or(min_freq_khz);
    let hw_max_freq_khz = read_u64(&dir.join("cpuinfo_max_freq")).unwrap_or(max_freq_khz);
    Some(CpuFrequencyPolicy {
        policy: name.to_string(),
        cpus,
        governor,
        available_governors,
        current_freq_khz: read_u64(&dir.join("scaling_cur_freq")).unwrap_or(0),
        min_freq_khz,
        max_freq_khz,
        hw_min_freq_khz,
        hw_max_freq_khz,
        available_frequencies_khz: read_list_u64(&dir.join("scaling_available_frequencies")),
        energy_performance_preference: read_trim(&dir.join("energy_performance_preference")),
        available_epp: read_list_strings(&dir.join("energy_performance_available_preferences")),
    })
}

fn read_boost(sys_root: &Path) -> Option<bool> {
    let base = cpu_base(sys_root);
    if let Some(raw) = read_trim(&base.join("intel_pstate/no_turbo")) {
        return match raw.as_str() {
            "0" => Some(true),
            "1" => Some(false),
            _ => None,
        };
    }
    let raw = read_trim(&cpu_cpufreq_dir(sys_root).join("boost"))?;
    match raw.as_str() {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

/// Read the current cpufreq state from sysfs. `sys_root` is `/sys` in
/// production and a temporary directory in tests.
pub fn read_cpu_power(sys_root: &Path) -> CpuPowerInfo {
    let cpufreq = cpu_cpufreq_dir(sys_root);
    let mut dirs: Vec<(u32, String, PathBuf)> = Vec::new();
    if let Ok(entries) = fs::read_dir(&cpufreq) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if let Some(number) = policy_number(&name) {
                dirs.push((number, name, entry.path()));
            }
        }
    }
    dirs.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let mut policies = Vec::new();
    let mut scaling_driver = None;
    for (_, name, dir) in dirs {
        if let Some(policy) = read_cpu_policy(&dir, &name) {
            if scaling_driver.is_none() {
                scaling_driver = read_trim(&dir.join("scaling_driver"));
            }
            policies.push(policy);
        }
    }
    CpuPowerInfo {
        available: !policies.is_empty(),
        scaling_driver,
        boost: read_boost(sys_root),
        policies,
    }
}

fn valid_token(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn validate_update(policy: &CpuFrequencyPolicy, update: &CpuPowerUpdate) -> Result<(), PowerError> {
    if let Some(governor) = &update.governor {
        if !valid_token(governor) {
            return Err(PowerError::Invalid(format!(
                "invalid governor {governor:?}"
            )));
        }
        if !policy.available_governors.is_empty() && !policy.available_governors.contains(governor)
        {
            return Err(PowerError::Invalid(format!(
                "governor {governor} is not available on {} (available: {})",
                policy.policy,
                policy.available_governors.join(", ")
            )));
        }
    }
    if let Some(epp) = &update.energy_performance_preference {
        if !valid_token(epp) {
            return Err(PowerError::Invalid(format!(
                "invalid energy_performance_preference {epp:?}"
            )));
        }
        if policy.energy_performance_preference.is_none() {
            return Err(PowerError::Invalid(
                "energy_performance_preference is not supported on this host".into(),
            ));
        }
        if let Some(available) = &policy.available_epp
            && !available.contains(epp)
        {
            return Err(PowerError::Invalid(format!(
                "energy_performance_preference {epp} is not available on {} (available: {})",
                policy.policy,
                available.join(", ")
            )));
        }
    }
    let new_min = update.min_freq_khz.unwrap_or(policy.min_freq_khz);
    let new_max = update.max_freq_khz.unwrap_or(policy.max_freq_khz);
    for (field, value) in [
        ("min_freq_khz", update.min_freq_khz),
        ("max_freq_khz", update.max_freq_khz),
    ] {
        if let Some(value) = value
            && (value < policy.hw_min_freq_khz || value > policy.hw_max_freq_khz)
        {
            return Err(PowerError::Invalid(format!(
                "{field} {value} is outside the hardware range {}..={} kHz",
                policy.hw_min_freq_khz, policy.hw_max_freq_khz
            )));
        }
    }
    if new_min > new_max {
        return Err(PowerError::Invalid(format!(
            "min_freq_khz {new_min} is greater than max_freq_khz {new_max}"
        )));
    }
    Ok(())
}

fn write_value(path: &Path, value: &str) -> Result<(), PowerError> {
    fs::write(path, format!("{value}\n"))
        .map_err(|error| PowerError::Failed(format!("cannot write {}: {error}", path.display())))
}

fn write_boost(sys_root: &Path, enabled: bool) -> Result<(), PowerError> {
    let base = cpu_base(sys_root);
    let intel = base.join("intel_pstate/no_turbo");
    if intel.exists() {
        // no_turbo is inverted: 1 disables boost.
        return write_value(&intel, if enabled { "0" } else { "1" });
    }
    let boost = cpu_cpufreq_dir(sys_root).join("boost");
    if boost.exists() {
        return write_value(&boost, if enabled { "1" } else { "0" });
    }
    Err(PowerError::Invalid(
        "boost control is not available on this host".into(),
    ))
}

/// **Privileged:** writes sysfs and needs root. Executed by `nastra-agent`
/// over its socket (P2: B8 migrated, docs/security/privileged-operations.md);
/// `nastra-web` runs unprivileged and never calls this directly.
///
/// Apply a CPU power update to every cpufreq policy, then return the freshly
/// read state. Values are validated before any file is touched.
pub fn apply_cpu_power(
    sys_root: &Path,
    update: &CpuPowerUpdate,
) -> Result<CpuPowerInfo, PowerError> {
    if update.governor.is_none()
        && update.min_freq_khz.is_none()
        && update.max_freq_khz.is_none()
        && update.energy_performance_preference.is_none()
        && update.boost.is_none()
    {
        return Err(PowerError::Invalid(
            "at least one of governor, min_freq_khz, max_freq_khz, energy_performance_preference or boost is required".into(),
        ));
    }
    let info = read_cpu_power(sys_root);
    if !info.available {
        return Err(PowerError::Unavailable(
            "cpufreq is not available on this host".into(),
        ));
    }
    if update.boost.is_some() && info.boost.is_none() {
        return Err(PowerError::Invalid(
            "boost control is not available on this host".into(),
        ));
    }
    for policy in &info.policies {
        validate_update(policy, update)?;
    }
    if let Some(boost) = update.boost {
        write_boost(sys_root, boost)?;
    }
    for policy in &info.policies {
        let dir = cpu_policy_dir(sys_root, &policy.policy);
        let new_min = update.min_freq_khz.unwrap_or(policy.min_freq_khz);
        let new_max = update.max_freq_khz.unwrap_or(policy.max_freq_khz);
        let min_changed = new_min != policy.min_freq_khz;
        let max_changed = new_max != policy.max_freq_khz;
        // Keep min <= max at every step: when raising the lower bound past the
        // old upper bound, write max first; otherwise write min first.
        if min_changed && max_changed && new_min > policy.max_freq_khz {
            write_value(&dir.join("scaling_max_freq"), &new_max.to_string())?;
            write_value(&dir.join("scaling_min_freq"), &new_min.to_string())?;
        } else {
            if min_changed {
                write_value(&dir.join("scaling_min_freq"), &new_min.to_string())?;
            }
            if max_changed {
                write_value(&dir.join("scaling_max_freq"), &new_max.to_string())?;
            }
        }
        if let Some(governor) = &update.governor {
            write_value(&dir.join("scaling_governor"), governor)?;
        }
        if let Some(epp) = &update.energy_performance_preference {
            write_value(&dir.join("energy_performance_preference"), epp)?;
        }
    }
    Ok(read_cpu_power(sys_root))
}

// --- physical disks -------------------------------------------------------

/// One physical block device as seen under `/sys/block`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhysicalDiskInfo {
    pub name: String,
    pub path: String,
    pub model: String,
    pub size_bytes: u64,
    pub rotational: bool,
}

fn is_physical_disk_name(name: &str) -> bool {
    const EXCLUDED: [&str; 9] = ["loop", "ram", "zram", "sr", "fd", "dm-", "md", "nbd", "zd"];
    if EXCLUDED.iter().any(|prefix| name.starts_with(prefix)) {
        return false;
    }
    name.starts_with("sd")
        || name.starts_with("hd")
        || name.starts_with("vd")
        || name.starts_with("xvd")
        || name.starts_with("nvme")
        || name.starts_with("mmcblk")
}

/// List physical disks (system disks, HDDs, SSDs, NVMe) from `/sys/block`.
/// Virtual devices (loop, dm, md, zram, …) are skipped.
pub fn list_physical_disks(sys_root: &Path) -> Vec<PhysicalDiskInfo> {
    let mut disks = Vec::new();
    let Ok(entries) = fs::read_dir(sys_root.join("block")) else {
        return disks;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !is_physical_disk_name(&name) {
            continue;
        }
        let dir = entry.path();
        let size_bytes = read_u64(&dir.join("size"))
            .map(|sectors| sectors.saturating_mul(512))
            .unwrap_or(0);
        let model = read_trim(&dir.join("device/model")).unwrap_or_else(|| name.clone());
        let rotational = read_trim(&dir.join("queue/rotational")).as_deref() == Some("1");
        disks.push(PhysicalDiskInfo {
            path: format!("/dev/{name}"),
            name,
            model,
            size_bytes,
            rotational,
        });
    }
    disks.sort_by(|a, b| a.name.cmp(&b.name));
    disks
}

// --- disk standby ---------------------------------------------------------

/// Power mode reported by `smartctl -n standby`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DiskPowerState {
    Active,
    Standby,
    Sleep,
    Unknown,
}

/// Power state probe result for one disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskPowerStatus {
    pub state: DiskPowerState,
    /// The device replied to the power-mode probe (not missing / unsupported).
    pub supported: bool,
}

#[derive(Debug, Deserialize)]
struct SmartctlMessage {
    #[serde(default)]
    string: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct SmartctlMeta {
    #[serde(default)]
    messages: Vec<SmartctlMessage>,
}

#[derive(Debug, Deserialize)]
struct SmartctlPowerJson {
    #[serde(default)]
    power_mode: Option<String>,
    #[serde(default)]
    smartctl: Option<SmartctlMeta>,
    #[serde(default)]
    device: Option<serde_json::Value>,
    #[serde(default)]
    model_name: Option<String>,
}

/// Parse smartctl JSON output into a power state. Returns `None` when the
/// probe failed (device missing, permission denied, unusable output).
fn parse_smartctl_power_state(text: &str) -> Option<DiskPowerState> {
    let parsed: SmartctlPowerJson = serde_json::from_str(text).ok()?;
    if let Some(mode) = parsed.power_mode.as_deref() {
        let upper = mode.to_ascii_uppercase();
        if upper.contains("STANDBY") {
            return Some(DiskPowerState::Standby);
        }
        if upper.contains("SLEEP") {
            return Some(DiskPowerState::Sleep);
        }
        if upper.contains("ACTIVE") || upper.contains("IDLE") {
            return Some(DiskPowerState::Active);
        }
    }
    let mut failed = false;
    if let Some(meta) = &parsed.smartctl {
        for message in &meta.messages {
            let Some(raw) = &message.string else { continue };
            let upper = raw.to_ascii_uppercase();
            if upper.contains("STANDBY") {
                return Some(DiskPowerState::Standby);
            }
            if upper.contains("SLEEP") {
                return Some(DiskPowerState::Sleep);
            }
            if upper.contains("ACTIVE") || upper.contains("IDLE") {
                return Some(DiskPowerState::Active);
            }
            if upper.contains("FAILED")
                || upper.contains("DENIED")
                || upper.contains("NO SUCH DEVICE")
                || upper.contains("UNKNOWN")
            {
                failed = true;
            }
        }
    }
    if failed {
        return None;
    }
    if parsed.device.is_some() || parsed.model_name.is_some() {
        Some(DiskPowerState::Active)
    } else {
        None
    }
}

fn first_smartctl_message(text: &str) -> Option<String> {
    let parsed: SmartctlPowerJson = serde_json::from_str(text).ok()?;
    parsed
        .smartctl
        .and_then(|meta| meta.messages.into_iter().find_map(|message| message.string))
        .filter(|message| !message.trim().is_empty())
}

/// Query a disk's power mode without waking it (`smartctl -n standby`, which
/// exits 2 when the drive is in standby/sleep).
pub fn disk_power_status(runner: &dyn CommandRunner, device: &str) -> DiskPowerStatus {
    let args: Vec<String> = vec![
        "-j".into(),
        "-n".into(),
        "standby".into(),
        "-i".into(),
        device.into(),
    ];
    let out: CommandOutput = runner.run_output("smartctl", &args, POWER_COMMAND_TIMEOUT);
    if out.timed_out || out.stdout.is_empty() {
        return DiskPowerStatus {
            state: DiskPowerState::Unknown,
            supported: false,
        };
    }
    let text = String::from_utf8_lossy(&out.stdout);
    match parse_smartctl_power_state(&text) {
        Some(state) => DiskPowerStatus {
            state,
            supported: true,
        },
        None => DiskPowerStatus {
            state: DiskPowerState::Unknown,
            supported: false,
        },
    }
}

/// **Privileged:** touches device power state and needs root. Executed by
/// `nastra-agent` over its socket (P2: B9 migrated; the agent owns the idle
/// watcher, docs/security/privileged-operations.md); `nastra-web` runs
/// unprivileged and never calls this directly.
///
/// Put one disk into immediate standby (`smartctl -s standby,now`).
pub fn sleep_disk(runner: &dyn CommandRunner, device: &str) -> Result<(), String> {
    let args: Vec<String> = vec![
        "-j".into(),
        "-s".into(),
        "standby,now".into(),
        device.into(),
    ];
    let out = runner.run_output("smartctl", &args, POWER_COMMAND_TIMEOUT);
    if out.timed_out {
        return Err(format!("smartctl timed out putting {device} to standby"));
    }
    if out.code == Some(0) {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let detail = first_smartctl_message(&text);
    let reason = match (out.code, detail) {
        (Some(code), Some(message)) => format!("smartctl exited {code}: {message}"),
        (Some(code), None) => format!("smartctl exited {code}"),
        (None, Some(message)) => message,
        (None, None) => "smartctl is not available".to_string(),
    };
    Err(format!("cannot put {device} to standby: {reason}"))
}

// --- reboot / shutdown capability -----------------------------------------

/// Relative paths (under the root prefix) where Debian/Ubuntu drop the
/// "a reboot is required" marker file; any of them existing means pending
/// kernel/package updates need a reboot.
pub const REBOOT_REQUIRED_FILES: [&str; 2] = ["run/reboot-required", "var/run/reboot-required"];

/// Capability probe for the safe reboot/shutdown flow: whether the host
/// exposes the reboot/poweroff targets and an active logind. A host that
/// answers `false` everywhere degrades to the `unmanaged` state (recorded,
/// never an error), matching the mount/shares semantics.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RebootCapability {
    /// `reboot.target` has `LoadState=loaded`.
    pub reboot_target_loaded: bool,
    /// `poweroff.target` has `LoadState=loaded`.
    pub poweroff_target_loaded: bool,
    /// `systemd-logind` is active (the D-Bus execution path).
    pub logind_active: bool,
    /// `/run/reboot-required` (or `/var/run/...`) exists.
    pub reboot_required: bool,
}

impl RebootCapability {
    pub fn can_reboot(&self) -> bool {
        self.reboot_target_loaded && self.logind_active
    }

    pub fn can_power_off(&self) -> bool {
        self.poweroff_target_loaded && self.logind_active
    }

    pub fn can_power(&self) -> bool {
        self.can_reboot() || self.can_power_off()
    }
}

/// Read one `Property=` line from `systemctl show <unit> -p <Property>`.
fn systemctl_show_property(
    runner: &dyn CommandRunner,
    unit: &str,
    property: &str,
) -> Option<String> {
    let args: Vec<String> = vec!["show".into(), unit.into(), "-p".into(), property.into()];
    let out: CommandOutput = runner.run_output("systemctl", &args, POWER_COMMAND_TIMEOUT);
    if out.timed_out {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let prefix = format!("{property}=");
    text.lines()
        .find_map(|line| line.trim().strip_prefix(&prefix).map(str::to_string))
}

fn unit_state_is(runner: &dyn CommandRunner, unit: &str, property: &str, value: &str) -> bool {
    systemctl_show_property(runner, unit, property).as_deref() == Some(value)
}

/// Probe the reboot/shutdown capability. `root` is `/` in production and a
/// temporary directory in tests (the `reboot-required` marker lookup).
pub fn reboot_capability(runner: &dyn CommandRunner, root: &Path) -> RebootCapability {
    RebootCapability {
        reboot_target_loaded: unit_state_is(runner, "reboot.target", "LoadState", "loaded"),
        poweroff_target_loaded: unit_state_is(runner, "poweroff.target", "LoadState", "loaded"),
        logind_active: unit_state_is(runner, "systemd-logind.service", "ActiveState", "active"),
        reboot_required: REBOOT_REQUIRED_FILES
            .iter()
            .any(|rel| root.join(rel).exists()),
    }
}

// --- reboot / shutdown safety checklist ------------------------------------

/// Snapshot of everything the plan's safety checklist observes. Every item
/// goes into the plan fingerprint, so a change between plan and apply makes
/// the plan stale (`PLAN_STALE`, `docs/api.md`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RebootChecklist {
    /// Running rsync processes (`pid <pid>`); non-empty is a hard block
    /// (recorded decision: no force option in v1).
    pub sync_tasks: Vec<String>,
    /// Temporary mounts under `/mnt/` that apply must unmount before the
    /// power action; a failed unmount aborts the reboot.
    pub temp_mounts: Vec<String>,
    /// Established share client connections (SMB :445 / NFS :2049).
    pub share_clients: Vec<String>,
    /// Queued systemd jobs (`systemctl list-jobs`).
    pub pending_jobs: Vec<String>,
    /// Active logind login sessions (`loginctl list-sessions`).
    pub login_sessions: Vec<String>,
    /// The `reboot-required` marker exists.
    pub reboot_required: bool,
}

/// Scan `/proc/<pid>/comm` for running rsync processes. Virtual devices and
/// unreadable pids are skipped; a host without `/proc` reports none.
pub fn running_sync_tasks(proc_root: &Path) -> Vec<String> {
    let mut tasks = Vec::new();
    let Ok(entries) = fs::read_dir(proc_root) else {
        return tasks;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.chars().all(|c| c.is_ascii_digit()) || name.is_empty() {
            continue;
        }
        if read_trim(&entry.path().join("comm")).as_deref() == Some("rsync") {
            tasks.push(format!("pid {name}"));
        }
    }
    tasks.sort();
    tasks
}

/// Decode the `\040`-style octal escapes the kernel uses in mountinfo fields.
fn unescape_mount_field(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let mut code = String::new();
        for _ in 0..3 {
            match chars.peek() {
                Some(d) if d.is_ascii_digit() => code.push(chars.next().unwrap()),
                _ => break,
            }
        }
        match u8::from_str_radix(&code, 8) {
            Ok(byte) if code.len() == 3 => out.push(byte as char),
            _ => out.push('\\'),
        }
    }
    out
}

/// Temporary mounts under `/mnt/` from `/proc/self/mountinfo` (field 5 is
/// the mount point). Nastra mounts are always temporary (never in fstab),
/// so these are exactly the mounts a reboot would drop mid-use.
pub fn temporary_mounts(proc_root: &Path) -> Vec<String> {
    let Ok(raw) = fs::read_to_string(proc_root.join("self/mountinfo")) else {
        return Vec::new();
    };
    let mut mounts: Vec<String> = raw
        .lines()
        .filter_map(|line| line.split(' ').nth(4))
        .map(unescape_mount_field)
        .filter(|mountpoint| mountpoint.starts_with("/mnt/"))
        .collect();
    mounts.sort();
    mounts.dedup();
    mounts
}

/// Decode a little-endian IPv4 word as `/proc/net/tcp` prints it.
fn decode_ipv4_le(hex: &str) -> Option<String> {
    let value = u32::from_str_radix(hex, 16).ok()?;
    Some(format!(
        "{}.{}.{}.{}",
        value & 0xFF,
        (value >> 8) & 0xFF,
        (value >> 16) & 0xFF,
        (value >> 24) & 0xFF
    ))
}

/// Established share client connections from `/proc/net/tcp{,6}`: local port
/// 445 is SMB, 2049 is NFS, state `01` is ESTABLISHED. Clients are listed so
/// the plan can warn that a reboot drops their sessions.
pub fn share_clients(proc_root: &Path) -> Vec<String> {
    let mut clients = Vec::new();
    for (file, family) in [("net/tcp", "tcp4"), ("net/tcp6", "tcp6")] {
        let Ok(raw) = fs::read_to_string(proc_root.join(file)) else {
            continue;
        };
        for line in raw.lines().skip(1) {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if fields.len() < 4 || fields[3] != "01" {
                continue;
            }
            let (_, local_port) = fields[1].split_once(':').unwrap_or(("", ""));
            let Ok(port) = u16::from_str_radix(local_port, 16) else {
                continue;
            };
            let protocol = match port {
                445 => "smb",
                2049 => "nfs",
                _ => continue,
            };
            let (remote_hex, remote_port) = fields[2].split_once(':').unwrap_or(("", ""));
            if remote_port.is_empty() {
                continue;
            }
            let remote = if family == "tcp4" {
                decode_ipv4_le(remote_hex).unwrap_or_else(|| remote_hex.to_string())
            } else {
                remote_hex.to_string()
            };
            clients.push(format!("{protocol} {remote}"));
        }
    }
    clients.sort();
    clients
}

/// Queued systemd jobs (`systemctl list-jobs --plain --no-legend`). Jobs in
/// the queue tell the plan that systemd itself has pending transitions.
pub fn pending_systemd_jobs(runner: &dyn CommandRunner) -> Vec<String> {
    let args: Vec<String> = vec!["list-jobs".into(), "--plain".into(), "--no-legend".into()];
    let out: CommandOutput = runner.run_output("systemctl", &args, POWER_COMMAND_TIMEOUT);
    if out.timed_out {
        return Vec::new();
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
}

/// Active logind sessions (`loginctl list-sessions --no-legend`). Sessions
/// are informational: the checklist warns, it does not block.
pub fn login_sessions(runner: &dyn CommandRunner) -> Vec<String> {
    let args: Vec<String> = vec!["list-sessions".into(), "--no-legend".into()];
    let out: CommandOutput = runner.run_output("loginctl", &args, POWER_COMMAND_TIMEOUT);
    if out.timed_out {
        return Vec::new();
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
}

/// Full checklist snapshot. `root` is `/` in production (also the procfs and
/// `reboot-required` root); probe failures degrade to empty lists — a probe
/// that cannot read the host must not fabricate blockers, and the plan's
/// hard block only fires on observed sync tasks.
pub fn reboot_checklist(runner: &dyn CommandRunner, root: &Path) -> RebootChecklist {
    let proc_root = root.join("proc");
    RebootChecklist {
        sync_tasks: running_sync_tasks(&proc_root),
        temp_mounts: temporary_mounts(&proc_root),
        share_clients: share_clients(&proc_root),
        pending_jobs: pending_systemd_jobs(runner),
        login_sessions: login_sessions(runner),
        reboot_required: REBOOT_REQUIRED_FILES
            .iter()
            .any(|rel| root.join(rel).exists()),
    }
}

/// Load the persisted power profile, falling back to Balanced when missing or invalid.
pub async fn load_power_profile(
    db: &nastra_core::db::Db,
) -> Result<PowerProfile, nastra_core::db::DbError> {
    let Some(raw) = db.get_setting(POWER_PROFILE_SETTING_KEY).await? else {
        return Ok(PowerProfile::Balanced);
    };
    match serde_json::from_str::<PowerProfile>(&raw) {
        Ok(profile) => Ok(profile),
        Err(_) => {
            tracing::warn!("stored power profile is invalid; using Balanced");
            Ok(PowerProfile::Balanced)
        }
    }
}

/// Persist the power profile to the settings table.
pub async fn save_power_profile(
    db: &nastra_core::db::Db,
    profile: PowerProfile,
) -> Result<(), nastra_core::db::DbError> {
    let raw = serde_json::to_string(&profile).unwrap_or_else(|_| "\"balanced\"".into());
    db.set_setting(POWER_PROFILE_SETTING_KEY, &raw).await
}

/// Apply a power profile to the host by converting it to a CpuPowerUpdate.
pub fn apply_power_profile(
    sys_root: &Path,
    profile: PowerProfile,
    info: &CpuPowerInfo,
) -> Result<CpuPowerInfo, PowerError> {
    let update = profile.to_update(info);
    apply_cpu_power(sys_root, &update)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capability::{CommandOutput, CommandResult};
    use std::cell::RefCell;
    use std::time::Duration;

    /// Minimal temporary directory for sysfs fixtures (no extra dependency).
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let unique = format!(
                "nastra-power-test-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            );
            let path = std::env::temp_dir().join(unique);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct PowerMock {
        result: CommandResult,
        raw: Option<CommandOutput>,
        calls: RefCell<Vec<String>>,
    }

    impl PowerMock {
        fn ok(stdout: &str) -> Self {
            Self {
                result: CommandResult::Succeeded(stdout.as_bytes().to_vec()),
                raw: None,
                calls: RefCell::new(Vec::new()),
            }
        }

        fn failed() -> Self {
            Self {
                result: CommandResult::Failed,
                raw: None,
                calls: RefCell::new(Vec::new()),
            }
        }

        fn raw(stdout: &str, code: Option<i32>) -> Self {
            Self {
                result: CommandResult::Failed,
                raw: Some(CommandOutput {
                    stdout: stdout.as_bytes().to_vec(),
                    code,
                    timed_out: false,
                }),
                calls: RefCell::new(Vec::new()),
            }
        }
    }

    impl CommandRunner for PowerMock {
        fn run(&self, command: &str, args: &[String], _timeout: Duration) -> CommandResult {
            self.calls
                .borrow_mut()
                .push(format!("{command} {}", args.join(" ")));
            self.result.clone()
        }

        fn run_output(&self, command: &str, args: &[String], _timeout: Duration) -> CommandOutput {
            self.calls
                .borrow_mut()
                .push(format!("{command} {}", args.join(" ")));
            match &self.raw {
                Some(out) => out.clone(),
                None => match &self.result {
                    CommandResult::Succeeded(stdout) => CommandOutput {
                        stdout: stdout.clone(),
                        code: Some(0),
                        timed_out: false,
                    },
                    CommandResult::Failed => CommandOutput::default(),
                    CommandResult::TimedOut => CommandOutput {
                        stdout: Vec::new(),
                        code: None,
                        timed_out: true,
                    },
                },
            }
        }
    }

    fn fake_cpufreq(root: &Path) {
        let policy = root.join("devices/system/cpu/cpufreq/policy0");
        fs::create_dir_all(&policy).unwrap();
        fs::write(policy.join("related_cpus"), "0 1\n").unwrap();
        fs::write(policy.join("scaling_governor"), "performance\n").unwrap();
        fs::write(
            policy.join("scaling_available_governors"),
            "conservative ondemand userspace powersave performance schedutil\n",
        )
        .unwrap();
        fs::write(policy.join("scaling_cur_freq"), "2400000\n").unwrap();
        fs::write(policy.join("scaling_min_freq"), "800000\n").unwrap();
        fs::write(policy.join("scaling_max_freq"), "3200000\n").unwrap();
        fs::write(policy.join("cpuinfo_min_freq"), "800000\n").unwrap();
        fs::write(policy.join("cpuinfo_max_freq"), "3200000\n").unwrap();
        fs::write(
            policy.join("scaling_available_frequencies"),
            "800000 1600000 2400000 3200000\n",
        )
        .unwrap();
        fs::write(policy.join("scaling_driver"), "acpi-cpufreq\n").unwrap();
        fs::write(
            policy.join("energy_performance_preference"),
            "balance_power\n",
        )
        .unwrap();
        fs::write(
            policy.join("energy_performance_available_preferences"),
            "default performance balance_performance balance_power power\n",
        )
        .unwrap();
        fs::write(root.join("devices/system/cpu/cpufreq/boost"), "1\n").unwrap();
    }

    #[test]
    fn reads_cpufreq_policies_and_boost() {
        let dir = TempDir::new();
        fake_cpufreq(dir.path());
        let info = read_cpu_power(dir.path());
        assert!(info.available);
        assert_eq!(info.boost, Some(true));
        assert_eq!(info.scaling_driver.as_deref(), Some("acpi-cpufreq"));
        assert_eq!(info.policies.len(), 1);
        let policy = &info.policies[0];
        assert_eq!(policy.policy, "policy0");
        assert_eq!(policy.cpus, vec![0, 1]);
        assert_eq!(policy.governor, "performance");
        assert_eq!(policy.min_freq_khz, 800_000);
        assert_eq!(policy.max_freq_khz, 3_200_000);
        assert_eq!(
            policy.available_frequencies_khz.as_deref(),
            Some(&[800_000, 1_600_000, 2_400_000, 3_200_000][..])
        );
        assert_eq!(
            policy.energy_performance_preference.as_deref(),
            Some("balance_power")
        );
        assert_eq!(policy.available_epp.as_ref().map(|v| v.len()), Some(5));
    }

    #[test]
    fn reports_unavailable_without_cpufreq() {
        let dir = TempDir::new();
        let info = read_cpu_power(dir.path());
        assert!(!info.available);
        assert!(info.policies.is_empty());
        let err = apply_cpu_power(
            dir.path(),
            &CpuPowerUpdate {
                governor: Some("powersave".into()),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(matches!(err, PowerError::Unavailable(_)));
    }

    #[test]
    fn applies_governor_frequency_epp_and_boost() {
        let dir = TempDir::new();
        fake_cpufreq(dir.path());
        let updated = apply_cpu_power(
            dir.path(),
            &CpuPowerUpdate {
                governor: Some("schedutil".into()),
                min_freq_khz: Some(1_600_000),
                max_freq_khz: Some(2_400_000),
                energy_performance_preference: Some("power".into()),
                boost: Some(false),
            },
        )
        .unwrap();
        let policy = &updated.policies[0];
        assert_eq!(policy.governor, "schedutil");
        assert_eq!(policy.min_freq_khz, 1_600_000);
        assert_eq!(policy.max_freq_khz, 2_400_000);
        assert_eq!(
            policy.energy_performance_preference.as_deref(),
            Some("power")
        );
        assert_eq!(updated.boost, Some(false));
        let raw = fs::read_to_string(
            dir.path()
                .join("devices/system/cpu/cpufreq/policy0/scaling_governor"),
        )
        .unwrap();
        assert_eq!(raw.trim(), "schedutil");
    }

    #[test]
    fn rejects_invalid_cpu_updates() {
        let dir = TempDir::new();
        fake_cpufreq(dir.path());
        let empty = apply_cpu_power(dir.path(), &CpuPowerUpdate::default()).unwrap_err();
        assert!(matches!(empty, PowerError::Invalid(_)));
        let gov = apply_cpu_power(
            dir.path(),
            &CpuPowerUpdate {
                governor: Some("bogus".into()),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(matches!(gov, PowerError::Invalid(_)));
        let range = apply_cpu_power(
            dir.path(),
            &CpuPowerUpdate {
                max_freq_khz: Some(9_000_000),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(matches!(range, PowerError::Invalid(_)));
        let order = apply_cpu_power(
            dir.path(),
            &CpuPowerUpdate {
                min_freq_khz: Some(2_400_000),
                max_freq_khz: Some(1_600_000),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(matches!(order, PowerError::Invalid(_)));
        let epp = apply_cpu_power(
            dir.path(),
            &CpuPowerUpdate {
                energy_performance_preference: Some("turbo".into()),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(matches!(epp, PowerError::Invalid(_)));
    }

    #[test]
    fn lists_physical_disks_and_rotation() {
        let dir = TempDir::new();
        let block = dir.path().join("block");
        fs::create_dir_all(block.join("sda/queue")).unwrap();
        fs::create_dir_all(block.join("sda/device")).unwrap();
        fs::write(block.join("sda/size"), "1000\n").unwrap();
        fs::write(block.join("sda/device/model"), "Test HDD\n").unwrap();
        fs::write(block.join("sda/queue/rotational"), "1\n").unwrap();
        fs::create_dir_all(block.join("nvme0n1/queue")).unwrap();
        fs::write(block.join("nvme0n1/size"), "2000\n").unwrap();
        fs::write(block.join("nvme0n1/queue/rotational"), "0\n").unwrap();
        fs::create_dir_all(block.join("loop0")).unwrap();
        let disks = list_physical_disks(dir.path());
        assert_eq!(disks.len(), 2);
        assert_eq!(disks[0].name, "nvme0n1");
        assert!(!disks[0].rotational);
        assert_eq!(disks[1].name, "sda");
        assert!(disks[1].rotational);
        assert_eq!(disks[1].size_bytes, 512_000);
        assert_eq!(disks[1].model, "Test HDD");
    }

    #[test]
    fn parses_smartctl_power_modes() {
        let active = r#"{"json_format_version":[1,0],"smartctl":{"version":[7,3],"messages":[],"exit_status":0},"device":{"name":"/dev/sdb"},"model_name":"ST4000"}"#;
        assert_eq!(
            parse_smartctl_power_state(active),
            Some(DiskPowerState::Active)
        );
        let standby = r#"{"json_format_version":[1,0],"smartctl":{"version":[7,3],"messages":[{"string":"Device is in STANDBY mode, exit(2)","severity":"information"}],"exit_status":2},"device":{"name":"/dev/sdb"}}"#;
        assert_eq!(
            parse_smartctl_power_state(standby),
            Some(DiskPowerState::Standby)
        );
        let sleep = r#"{"smartctl":{"messages":[{"string":"Device is in SLEEP mode, exit(2)"}]}}"#;
        assert_eq!(
            parse_smartctl_power_state(sleep),
            Some(DiskPowerState::Sleep)
        );
        let missing = r#"{"json_format_version":[1,0],"smartctl":{"messages":[{"string":"Smartctl open device: /dev/sda failed: No such device","severity":"error"}],"exit_status":2}}"#;
        assert_eq!(parse_smartctl_power_state(missing), None);
    }

    #[test]
    fn disk_status_uses_no_spin_check_and_treats_exit_two_as_state() {
        let standby = r#"{"smartctl":{"messages":[{"string":"Device is in STANDBY mode, exit(2)"}],"exit_status":2},"device":{"name":"/dev/sdb"}}"#;
        let runner = PowerMock::raw(standby, Some(2));
        let status = disk_power_status(&runner, "/dev/sdb");
        assert_eq!(status.state, DiskPowerState::Standby);
        assert!(status.supported);
        assert_eq!(
            runner.calls.borrow().as_slice(),
            ["smartctl -j -n standby -i /dev/sdb"]
        );

        let missing = r#"{"smartctl":{"messages":[{"string":"Smartctl open device: /dev/sda failed: No such device"}]}}"#;
        let runner = PowerMock::raw(missing, Some(2));
        let status = disk_power_status(&runner, "/dev/sda");
        assert_eq!(status.state, DiskPowerState::Unknown);
        assert!(!status.supported);

        let runner = PowerMock::failed();
        assert_eq!(
            disk_power_status(&runner, "/dev/sda").state,
            DiskPowerState::Unknown
        );
    }

    /// Runner answering per exact command line; unknown commands fail.
    struct ProbeMock {
        answers: std::collections::HashMap<String, String>,
        calls: RefCell<Vec<String>>,
    }

    impl ProbeMock {
        fn new(answers: &[(&str, &str)]) -> Self {
            Self {
                answers: answers
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
                calls: RefCell::new(Vec::new()),
            }
        }
    }

    impl CommandRunner for ProbeMock {
        fn run(&self, command: &str, args: &[String], _timeout: Duration) -> CommandResult {
            self.calls
                .borrow_mut()
                .push(format!("{command} {}", args.join(" ")));
            CommandResult::Failed
        }

        fn run_output(&self, command: &str, args: &[String], _timeout: Duration) -> CommandOutput {
            let line = format!("{command} {}", args.join(" "));
            self.calls.borrow_mut().push(line.clone());
            match self.answers.get(&line) {
                Some(stdout) => CommandOutput {
                    stdout: stdout.clone().into_bytes(),
                    code: Some(0),
                    timed_out: false,
                },
                None => CommandOutput::default(),
            }
        }
    }

    fn fake_proc(root: &Path, pids: &[(&str, &str)]) {
        for (pid, comm) in pids {
            let dir = root.join("proc").join(pid);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("comm"), format!("{comm}\n")).unwrap();
        }
    }

    #[test]
    fn reboot_capability_reads_target_and_logind_states() {
        let dir = TempDir::new();
        let runner = ProbeMock::new(&[
            (
                "systemctl show reboot.target -p LoadState",
                "LoadState=loaded\n",
            ),
            (
                "systemctl show poweroff.target -p LoadState",
                "LoadState=loaded\n",
            ),
            (
                "systemctl show systemd-logind.service -p ActiveState",
                "ActiveState=active\n",
            ),
        ]);
        let capability = reboot_capability(&runner, dir.path());
        assert!(capability.can_reboot());
        assert!(capability.can_power_off());
        assert!(!capability.reboot_required);
        fs::create_dir_all(dir.path().join("run")).unwrap();
        fs::write(dir.path().join("run/reboot-required"), "").unwrap();
        let capability = reboot_capability(&runner, dir.path());
        assert!(capability.reboot_required);

        // No systemctl (development host): everything false, unmanaged.
        let runner = ProbeMock::new(&[]);
        let capability = reboot_capability(&runner, dir.path());
        assert!(!capability.can_power());
    }

    #[test]
    fn running_sync_tasks_find_only_rsync_processes() {
        let dir = TempDir::new();
        fake_proc(
            dir.path(),
            &[("100", "rsync"), ("101", "bash"), ("200", "rsync")],
        );
        fs::create_dir_all(dir.path().join("proc/not-a-pid")).unwrap();
        let tasks = running_sync_tasks(&dir.path().join("proc"));
        assert_eq!(tasks, vec!["pid 100", "pid 200"]);
        // Missing /proc reports nothing, never fabricates a blocker.
        assert!(running_sync_tasks(Path::new("/nonexistent/proc")).is_empty());
    }

    #[test]
    fn temporary_mounts_only_list_mnt_prefix_with_unescaping() {
        let dir = TempDir::new();
        let proc = dir.path().join("proc/self");
        fs::create_dir_all(&proc).unwrap();
        fs::write(
            proc.join("mountinfo"),
            "36 35 98:0 / /mnt/data rw\n\
             37 36 8:1 / /mnt/my\\040disk rw\n\
             25 24 0:21 / / rw -\n\
             30 25 8:2 / /mnt rw -\n",
        )
        .unwrap();
        let mounts = temporary_mounts(&dir.path().join("proc"));
        assert_eq!(mounts, vec!["/mnt/data", "/mnt/my disk"]);
        assert!(temporary_mounts(Path::new("/nonexistent/proc")).is_empty());
    }

    #[test]
    fn share_clients_list_established_smb_and_nfs_connections() {
        let dir = TempDir::new();
        let net = dir.path().join("proc/net");
        fs::create_dir_all(&net).unwrap();
        // Local 127.0.0.1:445 (0100007F:01BD) from an established client.
        fs::write(
            net.join("tcp"),
            "  sl  local_address rem_address   st tx_queue rx_queue\n\
             0: 0100007F:01BD 0100007F:C000 01 00000000:00000000 1000 0 1 20 4 30 1 100 6\n\
             1: 0100007F:0CFA 0100007F:C001 01 00000000:00000000 1000 0 1 20 4 30 1 100 6\n\
             2: 0100007F:01BD 00000000:0000 0A 00000000:00000000 1000 0 1 20 4 30 1 100 6\n",
        )
        .unwrap();
        fs::write(net.join("tcp6"), "").unwrap();
        let clients = share_clients(&dir.path().join("proc"));
        assert_eq!(clients, vec!["smb 127.0.0.1"]);
        assert!(share_clients(Path::new("/nonexistent/proc")).is_empty());
    }

    #[test]
    fn checklist_combines_probes_and_survives_missing_tools() {
        let dir = TempDir::new();
        fake_proc(dir.path(), &[("42", "rsync")]);
        let proc = dir.path().join("proc/self");
        fs::create_dir_all(&proc).unwrap();
        fs::write(proc.join("mountinfo"), "1 2 0:1 / / rw -\n").unwrap();
        let runner = ProbeMock::new(&[
            (
                "systemctl list-jobs --plain --no-legend",
                "1 start foo.service waiting\n",
            ),
            (
                "loginctl list-sessions --no-legend",
                "  1 c1 alma seat tty1\n",
            ),
        ]);
        let checklist = reboot_checklist(&runner, dir.path());
        assert_eq!(checklist.sync_tasks, vec!["pid 42"]);
        assert!(checklist.temp_mounts.is_empty());
        assert_eq!(checklist.pending_jobs, vec!["1 start foo.service waiting"]);
        assert_eq!(checklist.login_sessions, vec!["1 c1 alma seat tty1"]);
        assert!(!checklist.reboot_required);

        // Missing systemctl/loginctl: empty lists, still a valid snapshot.
        let checklist = reboot_checklist(&ProbeMock::new(&[]), dir.path());
        assert!(checklist.pending_jobs.is_empty());
        assert!(checklist.login_sessions.is_empty());
    }

    #[test]
    fn sleep_disk_reports_success_and_failure() {
        let runner = PowerMock::ok(r#"{"smartctl":{"exit_status":0}}"#);
        assert!(sleep_disk(&runner, "/dev/sda").is_ok());
        assert_eq!(
            runner.calls.borrow().as_slice(),
            ["smartctl -j -s standby,now /dev/sda"]
        );

        let error = r#"{"smartctl":{"messages":[{"string":"Smartctl open device: /dev/sda failed: No such device"}],"exit_status":2}}"#;
        let runner = PowerMock::raw(error, Some(2));
        let err = sleep_disk(&runner, "/dev/sda").unwrap_err();
        assert!(err.contains("No such device"), "{err}");

        let runner = PowerMock::failed();
        assert!(sleep_disk(&runner, "/dev/sda").is_err());
    }

    #[test]
    fn power_profile_labels_and_keys() {
        assert_eq!(PowerProfile::Performance.key(), "performance");
        assert_eq!(PowerProfile::Balanced.key(), "balanced");
        assert_eq!(PowerProfile::PowerSave.key(), "powersave");
        assert_eq!(PowerProfile::Performance.label(), "性能优先");
        assert_eq!(PowerProfile::Balanced.label(), "平衡");
        assert_eq!(PowerProfile::PowerSave.label(), "省电");
    }

    #[test]
    fn power_profile_from_key() {
        assert_eq!(
            PowerProfile::from_key("performance"),
            Some(PowerProfile::Performance)
        );
        assert_eq!(
            PowerProfile::from_key("balanced"),
            Some(PowerProfile::Balanced)
        );
        assert_eq!(
            PowerProfile::from_key("powersave"),
            Some(PowerProfile::PowerSave)
        );
        assert_eq!(PowerProfile::from_key("invalid"), None);
    }

    #[test]
    fn power_profile_to_update_performance() {
        let dir = TempDir::new();
        fake_cpufreq(dir.path());
        let info = read_cpu_power(dir.path());
        let update = PowerProfile::Performance.to_update(&info);
        assert_eq!(update.governor, Some("performance".to_string()));
        assert_eq!(update.boost, Some(true));
        assert_eq!(
            update.energy_performance_preference,
            Some("performance".to_string())
        );
        assert!(update.max_freq_khz.is_some());
    }

    #[test]
    fn power_profile_to_update_balanced() {
        let dir = TempDir::new();
        fake_cpufreq(dir.path());
        let info = read_cpu_power(dir.path());
        let update = PowerProfile::Balanced.to_update(&info);
        assert!(update.governor.is_some());
        assert_eq!(update.boost, Some(true));
        assert_eq!(
            update.energy_performance_preference,
            Some("balance_performance".to_string())
        );
    }

    #[test]
    fn power_profile_to_update_powersave() {
        let dir = TempDir::new();
        fake_cpufreq(dir.path());
        let info = read_cpu_power(dir.path());
        let update = PowerProfile::PowerSave.to_update(&info);
        assert_eq!(update.governor, Some("powersave".to_string()));
        assert_eq!(update.boost, Some(false));
        assert_eq!(
            update.energy_performance_preference,
            Some("power".to_string())
        );
        assert!(update.min_freq_khz.is_some());
    }
}
