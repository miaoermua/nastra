//! Database backups (`docs/dependencies.md`, `docs/config.md`).
//!
//! Backups are plain copies of the database file under
//! `<data_dir>/backups/`. The write-ahead log is checkpointed first so the
//! copy is a complete snapshot. Two triggers are provided: before running new
//! migrations, and once per day.

use super::{Db, DbError, unix_seconds};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Subdirectory of the data dir that holds backups.
pub const BACKUP_DIR_NAME: &str = "backups";
const PRE_MIGRATION_PREFIX: &str = "nastra-pre-migration-";
const DAILY_PREFIX: &str = "nastra-daily-";
const SECONDS_PER_DAY: u64 = 86_400;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupKind {
    PreMigration,
    Daily,
}

impl BackupKind {
    pub fn prefix(self) -> &'static str {
        match self {
            Self::PreMigration => PRE_MIGRATION_PREFIX,
            Self::Daily => DAILY_PREFIX,
        }
    }
}

/// `<data_dir>/backups`
pub fn backup_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(BACKUP_DIR_NAME)
}

/// Checkpoint the database and copy its file into `<data_dir>/backups/`.
pub async fn backup_db(
    db: &Db,
    data_dir: &Path,
    kind: BackupKind,
    now: SystemTime,
) -> Result<PathBuf, DbError> {
    db.checkpoint().await?;
    let dir = backup_dir(data_dir);
    std::fs::create_dir_all(&dir)?;
    let dest = dir.join(format!("{}{}.db", kind.prefix(), unix_seconds(now)));
    std::fs::copy(db.path(), &dest)?;
    Ok(dest)
}

/// Backup taken before applying pending migrations to an existing database.
pub async fn backup_before_migration(
    db: &Db,
    data_dir: &Path,
    now: SystemTime,
) -> Result<PathBuf, DbError> {
    backup_db(db, data_dir, BackupKind::PreMigration, now).await
}

/// Take at most one daily backup for the UTC day `now` falls in. Returns
/// `None` when a daily backup for that day already exists.
pub async fn daily_backup(
    db: &Db,
    data_dir: &Path,
    now: SystemTime,
) -> Result<Option<PathBuf>, DbError> {
    let day = unix_seconds(now) / SECONDS_PER_DAY;
    if let Ok(entries) = std::fs::read_dir(backup_dir(data_dir)) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if let Some(rest) = name.strip_prefix(DAILY_PREFIX)
                && let Some(ts) = rest.strip_suffix(".db").and_then(|s| s.parse::<u64>().ok())
                && ts / SECONDS_PER_DAY == day
            {
                return Ok(None);
            }
        }
    }
    Ok(Some(backup_db(db, data_dir, BackupKind::Daily, now).await?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::users::{NewUser, Role};
    use std::time::{Duration, UNIX_EPOCH};

    async fn seeded_db(dir: &Path) -> Db {
        let db = Db::open(dir.join("nastra.db")).await.unwrap();
        db.migrate().await.unwrap();
        db.create_user(&NewUser {
            username: "admin".into(),
            password_hash: "hash".into(),
            role: Role::Admin,
            linux_user: None,
            linux_uid: None,
        })
        .await
        .unwrap();
        db
    }

    #[tokio::test]
    async fn backup_reopens_with_all_data() {
        let dir = tempfile::tempdir().unwrap();
        let db = seeded_db(dir.path()).await;
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);

        let backup = backup_db(&db, dir.path(), BackupKind::Daily, now)
            .await
            .unwrap();
        assert!(backup.starts_with(backup_dir(dir.path())));
        assert!(backup.exists());

        // The backup is a normal database file that opens and holds the data
        // written before the copy.
        let reopened = Db::open(&backup).await.unwrap();
        assert!(reopened.pending_migrations().await.unwrap().is_empty());
        let user = reopened.user_by_name("admin").await.unwrap().unwrap();
        assert_eq!(user.password_hash, "hash");
    }

    #[tokio::test]
    async fn daily_backup_runs_at_most_once_per_day() {
        let dir = tempfile::tempdir().unwrap();
        let db = seeded_db(dir.path()).await;
        let day1 = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let later_same_day = day1 + Duration::from_secs(3_600);
        let next_day = day1 + Duration::from_secs(SECONDS_PER_DAY);

        assert!(daily_backup(&db, dir.path(), day1).await.unwrap().is_some());
        assert!(
            daily_backup(&db, dir.path(), later_same_day)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            daily_backup(&db, dir.path(), next_day)
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            daily_backup(&db, dir.path(), next_day + Duration::from_secs(1))
                .await
                .unwrap()
                .is_none()
        );

        let mut names: Vec<String> = std::fs::read_dir(backup_dir(dir.path()))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names.len(), 2);
        assert!(names.iter().all(|n| n.starts_with(DAILY_PREFIX)));
    }

    #[tokio::test]
    async fn pre_migration_backup_uses_its_own_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let db = seeded_db(dir.path()).await;
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let backup = backup_before_migration(&db, dir.path(), now).await.unwrap();
        assert!(
            backup
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(PRE_MIGRATION_PREFIX)
        );
        let reopened = Db::open(&backup).await.unwrap();
        assert!(reopened.user_by_name("admin").await.unwrap().is_some());
    }
}
