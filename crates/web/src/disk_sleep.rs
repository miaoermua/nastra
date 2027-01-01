//! Disk standby (HDD spin-down) policy.
//!
//! The user-facing policy lives in the settings table under
//! [`DISK_SLEEP_SETTING_KEY`] as `{"enabled": bool, "idle_minutes": u32}`.
//! [`spawn_disk_sleep`] runs a background task that watches whole-disk I/O
//! counters in `/proc/diskstats` and puts a rotational disk into standby with
//! `smartctl -s standby,now` (via [`nastra_platform::sleep_disk`]) once it has
//! been idle for the configured time. A disk that receives I/O again resets
//! its idle timer; the read itself is enough to wake it, so no explicit wake
//! command is needed.

use crate::state::AppState;
use nastra_core::db::{Db, DbError};
use nastra_platform::{SystemRunner, list_physical_disks, sleep_disk};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Settings key holding the JSON-encoded [`DiskSleepConfig`].
pub const DISK_SLEEP_SETTING_KEY: &str = "storage.disk_sleep";
pub const DEFAULT_IDLE_MINUTES: u32 = 30;
pub const MIN_IDLE_MINUTES: u32 = 1;
pub const MAX_IDLE_MINUTES: u32 = 24 * 60;
/// How often the idle watcher samples disk counters / attempts standby.
pub const DISK_SLEEP_TICK: Duration = Duration::from_secs(15);
/// Minimum gap before retrying a failed standby command for the same disk.
pub const DISK_SLEEP_RETRY_MS: u64 = 60_000;

/// Persisted disk standby policy.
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
    /// Check value ranges. Both fields are always required in stored/request
    /// bodies so a partial update can never silently reset the other field.
    pub fn validate(&self) -> Result<(), String> {
        if !(MIN_IDLE_MINUTES..=MAX_IDLE_MINUTES).contains(&self.idle_minutes) {
            return Err(format!(
                "idle_minutes must be between {MIN_IDLE_MINUTES} and {MAX_IDLE_MINUTES}"
            ));
        }
        Ok(())
    }
}

/// Shared runtime copy of the policy (configured from the database at startup
/// and updated by `PUT /api/v1/storage/sleep`).
#[derive(Debug, Clone)]
pub struct DiskSleepRuntime {
    pub config: DiskSleepConfig,
    /// Bumped on every policy update so the background task restarts its idle
    /// timers instead of sleeping a disk immediately after it is enabled.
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

/// Load the persisted policy, falling back to the default when missing or
/// unreadable (logged, never fatal at startup).
pub async fn load_config(db: &Db) -> Result<DiskSleepConfig, DbError> {
    let Some(raw) = db.get_setting(DISK_SLEEP_SETTING_KEY).await? else {
        return Ok(DiskSleepConfig::default());
    };
    match serde_json::from_str::<DiskSleepConfig>(&raw) {
        Ok(config) if config.validate().is_ok() => Ok(config),
        _ => {
            tracing::warn!("stored disk sleep policy is invalid; using defaults");
            Ok(DiskSleepConfig::default())
        }
    }
}

/// Persist the policy JSON into the settings table.
pub async fn save_config(db: &Db, config: &DiskSleepConfig) -> Result<(), DbError> {
    let raw = serde_json::to_string(config).unwrap_or_else(|_| "{}".into());
    db.set_setting(DISK_SLEEP_SETTING_KEY, &raw).await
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
///
/// `sys_root`, `dev_root` and `diskstats_path` are `/sys`, `/dev` and
/// `/proc/diskstats` in production. Only rotational disks with an existing
/// device node are considered.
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

/// Spawn the background disk-idle watcher (called from `main`). It stops
/// polling when the policy is disabled, and restarts idle timers whenever the
/// policy revision changes.
pub fn spawn_disk_sleep(state: AppState) {
    tokio::spawn(async move {
        let mut trackers: HashMap<String, DiskIdleState> = HashMap::new();
        let mut revision = {
            let runtime = state
                .disk_sleep
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            runtime.revision
        };
        loop {
            tokio::time::sleep(DISK_SLEEP_TICK).await;
            let (config, current_revision) = {
                let runtime = state
                    .disk_sleep
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                (runtime.config.clone(), runtime.revision)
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
        fs::create_dir_all(block.join("nvme0n1/queue")).unwrap();
        fs::write(block.join("nvme0n1/size"), "2000\n").unwrap();
        fs::write(block.join("nvme0n1/queue/rotational"), "0\n").unwrap();
        fs::create_dir_all(root.join("dev")).unwrap();
        fs::write(root.join("dev/sda"), "").unwrap();
        fs::write(root.join("dev/nvme0n1"), "").unwrap();
        write_diskstats(root, 100, 50);
    }

    fn write_diskstats(root: &Path, read: u64, written: u64) {
        let line = format!(
            "   8       0 sda {read} 0 {read} 0 {written} 0 {written} 0 0 0 0\n   259       0 nvme0n1 1 0 1 0 1 0 1 0 0 0 0\n"
        );
        fs::create_dir_all(root.join("proc")).unwrap();
        fs::write(root.join("proc/diskstats"), line).unwrap();
    }

    #[test]
    fn config_validates_idle_range() {
        let good = DiskSleepConfig {
            enabled: true,
            idle_minutes: 30,
        };
        assert!(good.validate().is_ok());
        for bad in [0, MAX_IDLE_MINUTES + 1] {
            let config = DiskSleepConfig {
                enabled: true,
                idle_minutes: bad,
            };
            assert!(config.validate().is_err());
        }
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
        assert_eq!(trackers.len(), 1, "only rotational sda is tracked");

        // Still within the 60 s idle window.
        disk_sleep_tick(
            &config,
            30_000,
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

        // Idle long enough: sda gets the standby command, nvme is untouched.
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
        let sys = dir.path().join("sys");
        let dev = dir.path().join("dev");
        let diskstats = dir.path().join("proc/diskstats");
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
            &sys,
            &dev,
            &diskstats,
            &mut trackers,
            |_| panic!("must not sleep while disabled"),
        );
        assert!(trackers.is_empty());
    }

    #[test]
    fn failed_sleep_attempts_respect_retry_backoff() {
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
        let attempts = std::cell::Cell::new(0u32);
        let mut failing = |_: &str| -> Result<(), String> {
            attempts.set(attempts.get() + 1);
            Err("device is busy".into())
        };
        disk_sleep_tick(
            &config,
            1_000,
            &sys,
            &dev,
            &diskstats,
            &mut trackers,
            &mut failing,
        );
        disk_sleep_tick(
            &config,
            61_000,
            &sys,
            &dev,
            &diskstats,
            &mut trackers,
            &mut failing,
        );
        assert_eq!(attempts.get(), 1);
        disk_sleep_tick(
            &config,
            70_000,
            &sys,
            &dev,
            &diskstats,
            &mut trackers,
            &mut failing,
        );
        assert_eq!(attempts.get(), 1, "retry waits for the backoff window");
        disk_sleep_tick(
            &config,
            121_000,
            &sys,
            &dev,
            &diskstats,
            &mut trackers,
            &mut failing,
        );
        assert_eq!(attempts.get(), 2);
    }
}
