//! Disk standby (HDD spin-down) watcher — moved out of `nastra-web` in P2.
//!
//! `nastra-web` owns the user-facing configuration (database, settings UI);
//! the agent only executes: it watches whole-disk I/O counters in
//! `/proc/diskstats` and puts a rotational disk into standby with
//! `smartctl -s standby,now` once it has been idle for the configured time.
//! The policy arrives over the agent socket (`SetDiskSleep`) and is also
//! persisted to a small JSON file so the agent restores it on startup; the
//! web layer writes that file whenever the policy changes (B9 in
//! docs/security/privileged-operations.md).

use nastra_platform::{SystemRunner, list_physical_disks, sleep_disk};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// How often the idle watcher samples disk counters / attempts standby.
pub const DISK_SLEEP_TICK: Duration = Duration::from_secs(15);
/// Minimum gap before retrying a failed standby command for the same disk.
pub const DISK_SLEEP_RETRY_MS: u64 = 60_000;

/// Default idle window before a disk is put to standby.
pub const DEFAULT_IDLE_MINUTES: u32 = 30;

/// Persisted disk standby policy (mirrors the web-side config shape).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiskSleepConfig {
    pub enabled: bool,
    pub idle_minutes: u32,
}

impl Default for DiskSleepConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            idle_minutes: DEFAULT_IDLE_MINUTES,
        }
    }
}

impl DiskSleepConfig {
    /// Check value ranges; both fields are always present.
    pub fn validate(&self) -> Result<(), String> {
        if !(1..=24 * 60).contains(&self.idle_minutes) {
            return Err("idle_minutes must be between 1 and 1440".to_string());
        }
        Ok(())
    }
}

/// Shared runtime copy of the policy, mutated by `SetDiskSleep` requests and
/// read by the watcher task.
#[derive(Debug, Clone)]
pub struct DiskSleepRuntime {
    pub config: DiskSleepConfig,
    /// Bumped on every policy update so the watcher restarts its idle timers
    /// instead of sleeping a disk immediately after it is enabled.
    pub revision: u64,
}

impl Default for DiskSleepRuntime {
    fn default() -> Self {
        Self {
            config: DiskSleepConfig::default(),
            revision: 0,
        }
    }
}

/// Environment override for the restore file (development and tests).
pub const CONFIG_FILE_ENV: &str = "NASTRA_AGENT_DISK_SLEEP_CONFIG";
/// Packaged restore file written by `nastra-web` on every policy change.
pub const DEFAULT_CONFIG_FILE: &str = "/var/lib/nastra/disk-sleep.json";

/// Path of the restore file.
pub fn config_file() -> PathBuf {
    std::env::var_os(CONFIG_FILE_ENV)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_CONFIG_FILE))
}

/// Load the persisted policy from the restore file, falling back to the
/// default when missing or unreadable (logged, never fatal at startup).
pub fn load_config_file(path: &Path) -> DiskSleepConfig {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return DiskSleepConfig::default();
    };
    match serde_json::from_str::<DiskSleepConfig>(&raw) {
        Ok(config) if config.validate().is_ok() => config,
        _ => {
            tracing::warn!("stored disk sleep policy is invalid; using defaults");
            DiskSleepConfig::default()
        }
    }
}

/// Persist the policy to the restore file (best effort; the watcher keeps
/// running from the in-memory copy regardless).
pub fn save_config_file(path: &Path, config: &DiskSleepConfig) -> Result<(), String> {
    let raw = serde_json::to_string(config).map_err(|e| e.to_string())?;
    std::fs::write(path, raw).map_err(|e| format!("cannot write {path:?}: {e}"))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// Per-disk idle tracking state kept between watcher ticks.
#[derive(Debug, Clone)]
pub struct DiskIdleState {
    /// Whole-disk `(sectors_read, sectors_written)` at the previous tick.
    pub last_io: (u64, u64),
    /// Timestamp of the last observed I/O activity.
    pub idle_since_ms: u64,
    /// The disk was put to standby and no activity has been seen since.
    pub asleep: bool,
    /// Last failed/successful standby attempt, for retry backoff.
    pub last_attempt_ms: u64,
}

/// Read whole-disk counters from `/proc/diskstats` (fields 6 and 10, 1-based,
/// sectors read / written).
pub fn read_disk_io(diskstats: &Path, name: &str) -> Option<(u64, u64)> {
    let content = std::fs::read_to_string(diskstats).ok()?;
    for line in content.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 10 || fields[2] != name {
            continue;
        }
        let read: u64 = fields[5].parse().ok()?;
        let written: u64 = fields[9].parse().ok()?;
        return Some((read, written));
    }
    None
}

/// One idle-tracking tick. Pure apart from reading sysfs/proc and calling the
/// injected `sleep` command, so tests can drive it deterministically.
pub fn disk_sleep_tick(
    config: &DiskSleepConfig,
    now_ms: u64,
    sys_root: &Path,
    dev_root: &Path,
    diskstats_path: &Path,
    trackers: &mut HashMap<String, DiskIdleState>,
    mut sleep: impl FnMut(&str) -> Result<(), String>,
) {
    if !config.enabled {
        trackers.clear();
        return;
    }
    let idle_ms = u64::from(config.idle_minutes).saturating_mul(60_000);
    let disks: Vec<_> = list_physical_disks(sys_root)
        .into_iter()
        .filter(|disk| disk.rotational && dev_root.join(&disk.name).exists())
        .collect();
    let names: Vec<&str> = disks.iter().map(|disk| disk.name.as_str()).collect();
    trackers.retain(|name, _| names.contains(&name.as_str()));

    for disk in disks {
        let Some(counters) = read_disk_io(diskstats_path, &disk.name) else {
            continue;
        };
        let Some(state) = trackers.get_mut(&disk.name) else {
            trackers.insert(
                disk.name.clone(),
                DiskIdleState {
                    last_io: counters,
                    idle_since_ms: now_ms,
                    asleep: false,
                    last_attempt_ms: 0,
                },
            );
            continue;
        };
        if counters != state.last_io {
            state.last_io = counters;
            state.idle_since_ms = now_ms;
            state.asleep = false;
            state.last_attempt_ms = 0;
        }
        if state.asleep || now_ms.saturating_sub(state.idle_since_ms) < idle_ms {
            continue;
        }
        if state.last_attempt_ms != 0
            && now_ms.saturating_sub(state.last_attempt_ms) < DISK_SLEEP_RETRY_MS
        {
            continue;
        }
        state.last_attempt_ms = now_ms;
        let device = dev_root.join(&disk.name);
        let device = device.to_string_lossy().into_owned();
        match sleep(&device) {
            Ok(()) => {
                state.asleep = true;
                tracing::info!(disk = %disk.name, "disk entered standby after idle");
            }
            Err(error) => {
                tracing::debug!(disk = %disk.name, %error, "disk standby attempt failed");
            }
        }
    }
}

/// Lock helper that turns a poisoned mutex into a clean error message.
pub(crate) fn lock_runtime(runtime: &Mutex<DiskSleepRuntime>) -> Result<MutexGuard<'_, DiskSleepRuntime>, String> {
    runtime.lock().map_err(|_| "disk sleep runtime lock poisoned".to_string())
}

/// Spawn the background disk-idle watcher (called from agent startup). It
/// stops polling when the policy is disabled and restarts idle timers
/// whenever the policy revision changes.
pub fn spawn_watcher(runtime: std::sync::Arc<Mutex<DiskSleepRuntime>>) {
    tokio::spawn(async move {
        let mut trackers: HashMap<String, DiskIdleState> = HashMap::new();
        let mut revision = match lock_runtime(&runtime) {
            Ok(runtime) => runtime.revision,
            Err(error) => {
                tracing::warn!(%error, "disk sleep watcher cannot read initial policy");
                return;
            }
        };
        loop {
            tokio::time::sleep(DISK_SLEEP_TICK).await;
            let (config, current_revision) = match lock_runtime(&runtime) {
                Ok(runtime) => (runtime.config.clone(), runtime.revision),
                Err(error) => {
                    tracing::warn!(%error, "disk sleep watcher tick failed");
                    continue;
                }
            };
            if current_revision != revision {
                revision = current_revision;
                trackers.clear();
            }
            if !config.enabled {
                trackers.clear();
                continue;
            }
            let mut tick_trackers = std::mem::take(&mut trackers);
            let joined = tokio::task::spawn_blocking(move || {
                disk_sleep_tick(
                    &config,
                    now_ms(),
                    Path::new("/sys"),
                    Path::new("/dev"),
                    Path::new("/proc/diskstats"),
                    &mut tick_trackers,
                    |device| sleep_disk(&SystemRunner, device),
                );
                tick_trackers
            })
            .await;
            match joined {
                Ok(next) => trackers = next,
                Err(error) => tracing::warn!(%error, "disk sleep watcher tick failed"),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn fake_host(root: &Path) {
        let block = root.join("sys/block");
        fs::create_dir_all(block.join("sda/queue")).unwrap();
        fs::create_dir_all(block.join("sda/device")).unwrap();
        fs::write(block.join("sda/size"), "1000\n").unwrap();
        fs::write(block.join("sda/device/model"), "Test HDD\n").unwrap();
        fs::write(block.join("sda/queue/rotational"), "1\n").unwrap();
        fs::create_dir_all(root.join("dev")).unwrap();
        fs::write(root.join("dev/sda"), "").unwrap();
        write_diskstats(root, 100, 50);
    }

    fn write_diskstats(root: &Path, read: u64, written: u64) {
        let line = format!(
            "   8       0 sda {read} 0 {read} 0 {written} 0 {written} 0 0 0 0\n"
        );
        fs::create_dir_all(root.join("proc")).unwrap();
        fs::write(root.join("proc/diskstats"), line).unwrap();
    }

    #[test]
    fn config_round_trips_through_the_restore_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("disk-sleep.json");
        let config = DiskSleepConfig {
            enabled: true,
            idle_minutes: 15,
        };
        save_config_file(&path, &config).unwrap();
        assert_eq!(load_config_file(&path), config);
        // Missing file falls back to the default.
        assert_eq!(load_config_file(&dir.path().join("absent.json")), DiskSleepConfig::default());
        // Garbage falls back to the default too.
        fs::write(&path, "not json").unwrap();
        assert_eq!(load_config_file(&path), DiskSleepConfig::default());
    }

    #[test]
    fn tick_tracks_idle_and_sleeps_only_rotational_disks() {
        let dir = tempfile::tempdir().unwrap();
        fake_host(dir.path());
        let sys = dir.path().join("sys");
        let dev = dir.path().join("dev");
        let diskstats = dir.path().join("proc/diskstats");
        let config = DiskSleepConfig {
            enabled: true,
            idle_minutes: 1,
        };
        let mut trackers = HashMap::new();
        let mut sleep_calls: Vec<String> = Vec::new();

        // First tick only seeds the tracker: no standby immediately.
        disk_sleep_tick(
            &config,
            1_000,
            &sys,
            &dev,
            &diskstats,
            &mut trackers,
            |device| {
                sleep_calls.push(device.to_string());
                Ok(())
            },
        );
        assert!(sleep_calls.is_empty());

        // Idle long enough: sda gets the standby command.
        disk_sleep_tick(
            &config,
            61_000,
            &sys,
            &dev,
            &diskstats,
            &mut trackers,
            |device| {
                sleep_calls.push(device.to_string());
                Ok(())
            },
        );
        assert_eq!(sleep_calls, vec![dev.join("sda").to_string_lossy()]);
        assert!(trackers["sda"].asleep);

        // Once asleep it is not commanded again while counters stay flat.
        disk_sleep_tick(
            &config,
            122_000,
            &sys,
            &dev,
            &diskstats,
            &mut trackers,
            |device| {
                sleep_calls.push(device.to_string());
                Ok(())
            },
        );
        assert_eq!(sleep_calls.len(), 1);

        // New I/O wakes the disk and resets its idle timer.
        write_diskstats(dir.path(), 200, 50);
        disk_sleep_tick(
            &config,
            183_000,
            &sys,
            &dev,
            &diskstats,
            &mut trackers,
            |device| {
                sleep_calls.push(device.to_string());
                Ok(())
            },
        );
        assert!(!trackers["sda"].asleep);
        assert_eq!(sleep_calls.len(), 1);
    }

    #[test]
    fn disabled_policy_clears_trackers_and_never_sleeps() {
        let dir = tempfile::tempdir().unwrap();
        fake_host(dir.path());
        let config = DiskSleepConfig {
            enabled: false,
            idle_minutes: 1,
        };
        let mut trackers = HashMap::new();
        trackers.insert(
            "sda".to_string(),
            DiskIdleState {
                last_io: (0, 0),
                idle_since_ms: 0,
                asleep: false,
                last_attempt_ms: 0,
            },
        );
        disk_sleep_tick(
            &config,
            999_999,
            &dir.path().join("sys"),
            &dir.path().join("dev"),
            &dir.path().join("proc/diskstats"),
            &mut trackers,
            |_| panic!("must not sleep while disabled"),
        );
        assert!(trackers.is_empty());
    }

    #[test]
    fn failed_sleep_attempts_respect_retry_backoff() {
        let dir = tempfile::tempdir().unwrap();
        fake_host(dir.path());
        let config = DiskSleepConfig {
            enabled: true,
            idle_minutes: 1,
        };
        let mut trackers = HashMap::new();
        let attempts = std::cell::Cell::new(0u32);
        let mut failing = |_: &str| -> Result<(), String> {
            attempts.set(attempts.get() + 1);
            Err("device is busy".into())
        };
        disk_sleep_tick(
            &config,
            1_000,
            &dir.path().join("sys"),
            &dir.path().join("dev"),
            &dir.path().join("proc/diskstats"),
            &mut trackers,
            &mut failing,
        );
        disk_sleep_tick(
            &config,
            61_000,
            &dir.path().join("sys"),
            &dir.path().join("dev"),
            &dir.path().join("proc/diskstats"),
            &mut trackers,
            &mut failing,
        );
        assert_eq!(attempts.get(), 1);
        disk_sleep_tick(
            &config,
            70_000,
            &dir.path().join("sys"),
            &dir.path().join("dev"),
            &dir.path().join("proc/diskstats"),
            &mut trackers,
            &mut failing,
        );
        assert_eq!(attempts.get(), 1, "retry waits for the backoff window");
        disk_sleep_tick(
            &config,
            121_000,
            &dir.path().join("sys"),
            &dir.path().join("dev"),
            &dir.path().join("proc/diskstats"),
            &mut trackers,
            &mut failing,
        );
        assert_eq!(attempts.get(), 2);
    }
}