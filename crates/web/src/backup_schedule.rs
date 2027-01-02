//! Auto-backup scheduler (`docs/features.md` "备份与恢复").
//!
//! The daily backup is not taken once at startup any more: a background task
//! re-checks the auto-backup settings every [`CHECK_INTERVAL`] and writes the
//! daily archive as soon as the configured local time has been reached and no
//! daily backup exists for today's local date. A process that was down at the
//! scheduled time catches up on its first check after it comes up, and an
//! install with auto-backup switched off never writes one.
//!
//! The due check itself lives in `nastra_core::db::backup` ([`due_at`]) so it
//! is unit-testable without a running server.

use crate::state::AppState;
use nastra_core::db::archive::ArchivePaths;
use nastra_core::db::backup;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};
use tracing::{info, warn};

/// How often the scheduler re-checks whether the daily backup is due. Half a
/// minute keeps the configured `HH:MM` accurate to well under a minute
/// without waking the process up for nothing between checks.
pub const CHECK_INTERVAL: Duration = Duration::from_secs(30);

/// Archive sources of this process: the config directory
/// (`NASTRA_CONFIG_DIR`, else `/etc/nastra` as in `docs/config.md`) and the
/// certificate directory the TLS manager actually serves from.
pub fn archive_paths(state: &AppState) -> ArchivePaths {
    let mut paths = ArchivePaths::from_env();
    paths.certs_dir = Some(state.tls.certs_dir());
    paths
}

/// Start the auto-backup scheduler. The first check runs immediately, so a
/// backup missed while the process was down is taken right away.
pub fn spawn_backup_scheduler(state: AppState) {
    let paths = archive_paths(&state);
    tokio::spawn(async move {
        loop {
            run_scheduled_backup(&state, SystemTime::now(), &paths).await;
            tokio::time::sleep(CHECK_INTERVAL).await;
        }
    });
}

/// Take the daily backup when the settings say it is due; returns the archive
/// path when one was written. Failures are logged, never fatal — nothing was
/// written for today, so the next check tries again.
pub async fn run_scheduled_backup(
    state: &AppState,
    now: SystemTime,
    paths: &ArchivePaths,
) -> Option<PathBuf> {
    let data_dir = state.data_dir();
    let settings = match state.db.backup_settings().await {
        Ok(settings) => settings,
        Err(e) => {
            warn!(error = %e, "cannot read backup settings");
            return None;
        }
    };
    let has_today = backup::daily_backup_exists_for(&data_dir, now);
    if !backup::daily_backup_due(now, &settings, has_today) {
        return None;
    }
    match backup::daily_backup_with(&state.db, &data_dir, now, paths).await {
        Ok(Some(path)) => {
            info!(path = %path.display(), "daily backup written");
            Some(path)
        }
        Ok(None) => None,
        Err(e) => {
            warn!(error = %e, "daily backup failed");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nastra_core::db::backup::{BackupSettings, list_backups};

    async fn state(dir: &std::path::Path) -> AppState {
        let db = nastra_core::db::Db::open(dir.join("nastra.db"))
            .await
            .unwrap();
        db.migrate().await.unwrap();
        AppState::open_for_tests(db).await.unwrap()
    }

    #[tokio::test]
    async fn scheduler_takes_one_daily_backup_after_the_configured_time() {
        let dir = tempfile::tempdir().unwrap();
        let state = state(dir.path()).await;
        // Defaults: enabled, 03:00 local. Pick "now" well after 03:00 local
        // by using the current time and setting the time to midnight.
        state
            .db
            .set_backup_settings(&BackupSettings {
                auto_enabled: true,
                time: "00:00".into(),
            })
            .await
            .unwrap();
        let now = SystemTime::now();
        let paths = ArchivePaths::none();

        let written = run_scheduled_backup(&state, now, &paths).await;
        assert!(written.is_some(), "daily backup should have been taken");
        let written = written.unwrap();
        assert!(written.starts_with(dir.path().join("backups").join("daily")));
        assert!(
            written
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("nastra-daily-")
        );

        // A second check the same day does nothing.
        assert!(
            run_scheduled_backup(&state, now + Duration::from_secs(600), &paths)
                .await
                .is_none()
        );
        let daily: Vec<_> = list_backups(dir.path())
            .into_iter()
            .filter(|b| b.kind == backup::BackupKind::Daily)
            .collect();
        assert_eq!(daily.len(), 1);
    }

    #[tokio::test]
    async fn scheduler_does_nothing_when_auto_backup_is_off() {
        let dir = tempfile::tempdir().unwrap();
        let state = state(dir.path()).await;
        state
            .db
            .set_backup_settings(&BackupSettings {
                auto_enabled: false,
                time: "00:00".into(),
            })
            .await
            .unwrap();
        assert!(
            run_scheduled_backup(&state, SystemTime::now(), &ArchivePaths::none())
                .await
                .is_none()
        );
        assert!(list_backups(dir.path()).is_empty());
    }

    #[tokio::test]
    async fn scheduler_waits_for_the_configured_time() {
        let dir = tempfile::tempdir().unwrap();
        let state = state(dir.path()).await;
        // A time that is never reached today: one minute before "now" would
        // be fragile, so use the latest possible minute and pick an instant
        // that is earlier in the local day.
        let clock = backup::local_clock(SystemTime::now());
        if (clock.hour, clock.minute) == (23, 59) {
            return; // last minute of the day: nothing later to wait for
        }
        state
            .db
            .set_backup_settings(&BackupSettings {
                auto_enabled: true,
                time: "23:59".into(),
            })
            .await
            .unwrap();
        assert!(
            run_scheduled_backup(&state, SystemTime::now(), &ArchivePaths::none())
                .await
                .is_none()
        );
        assert!(list_backups(dir.path()).is_empty());
    }
}
