//! Disk standby (HDD spin-down) policy.
//!
//! The user-facing policy lives in the settings table under
//! [`DISK_SLEEP_SETTING_KEY`] as `{"enabled": bool, "idle_minutes": u32}`.
//! Web is the configuration owner only: whenever the policy changes, the
//! router pushes it to `nastra-agent` over the IPC socket, and the agent runs
//! the idle watcher (whole-disk counters in `/proc/diskstats`, standby via
//! `smartctl -s standby,now`) and restores the policy on startup from the
//! file the agent itself persists (B9, docs/security/privileged-operations.md).
//! This module keeps the config shape, validation and the database plumbing.

use nastra_core::db::{Db, DbError};
use serde::{Deserialize, Serialize};

/// Settings key holding the JSON-encoded [`DiskSleepConfig`].
pub const DISK_SLEEP_SETTING_KEY: &str = "storage.disk_sleep";
pub const DEFAULT_IDLE_MINUTES: u32 = 30;
pub const MIN_IDLE_MINUTES: u32 = 1;
pub const MAX_IDLE_MINUTES: u32 = 24 * 60;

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

#[cfg(test)]
mod tests {
    use super::*;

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
}
