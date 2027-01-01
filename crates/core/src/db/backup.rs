//! Database backups (`docs/backup-plan.md`).
//!
//! Every backup is a consistent snapshot produced by `VACUUM INTO` into a
//! temporary file next to the destination, verified by reopening it, then
//! atomically renamed into place; a failed backup is removed and never
//! touches existing backups. Files live under `<data_dir>/backups/` in
//! per-kind subdirectories with per-kind retention (`docs/backup-plan.md`
//! "保留策略"): `daily/` keeps the newest 7, `pre-migration/` the newest 10,
//! `pre-restore/` the newest 5. Manual `nastra admin backup` writes into
//! `daily/` under its own prefix and shares the daily retention.

use super::{Db, DbError, unix_seconds};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Subdirectory of the data dir that holds backups.
pub const BACKUP_DIR_NAME: &str = "backups";

/// Per-kind subdirectory names and file name prefixes.
pub const DAILY_DIR_NAME: &str = "daily";
pub const PRE_MIGRATION_DIR_NAME: &str = "pre-migration";
pub const PRE_RESTORE_DIR_NAME: &str = "pre-restore";

pub const DAILY_PREFIX: &str = "nastra-daily-";
pub const MANUAL_PREFIX: &str = "nastra-manual-";
pub const PRE_MIGRATION_PREFIX: &str = "nastra-pre-migration-";
pub const PRE_RESTORE_PREFIX: &str = "nastra-pre-restore-";

/// How many validated backups of each kind are kept (`docs/backup-plan.md`).
/// Manual backups live in `daily/` and share the daily retention.
pub const DAILY_RETENTION: usize = 7;
pub const PRE_MIGRATION_RETENTION: usize = 10;
pub const PRE_RESTORE_RETENTION: usize = 5;

const SECONDS_PER_DAY: u64 = 86_400;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupKind {
    Daily,
    /// `nastra admin backup` without a path; stored in `daily/`.
    Manual,
    PreMigration,
    PreRestore,
}

impl BackupKind {
    pub fn prefix(self) -> &'static str {
        match self {
            Self::Daily => DAILY_PREFIX,
            Self::Manual => MANUAL_PREFIX,
            Self::PreMigration => PRE_MIGRATION_PREFIX,
            Self::PreRestore => PRE_RESTORE_PREFIX,
        }
    }

    /// Subdirectory of [`BACKUP_DIR_NAME`] this kind writes into.
    pub fn dir_name(self) -> &'static str {
        match self {
            Self::Daily | Self::Manual => DAILY_DIR_NAME,
            Self::PreMigration => PRE_MIGRATION_DIR_NAME,
            Self::PreRestore => PRE_RESTORE_DIR_NAME,
        }
    }

    pub fn retention(self) -> usize {
        match self {
            Self::Daily | Self::Manual => DAILY_RETENTION,
            Self::PreMigration => PRE_MIGRATION_RETENTION,
            Self::PreRestore => PRE_RESTORE_RETENTION,
        }
    }

    /// File name prefixes counted for retention. Manual backups live in the
    /// daily directory, so both kinds count every `daily/` backup together.
    fn prefixes(self) -> &'static [&'static str] {
        match self {
            Self::Daily | Self::Manual => &[DAILY_PREFIX, MANUAL_PREFIX],
            Self::PreMigration => &[PRE_MIGRATION_PREFIX],
            Self::PreRestore => &[PRE_RESTORE_PREFIX],
        }
    }

    /// Whether a file name in this kind's directory counts toward retention.
    fn owns(self, name: &str) -> bool {
        self.prefixes().iter().any(|p| name.starts_with(*p))
    }
}

/// `<data_dir>/backups`
pub fn backup_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(BACKUP_DIR_NAME)
}

/// `<data_dir>/backups/<kind dir>`
pub fn kind_dir(data_dir: &Path, kind: BackupKind) -> PathBuf {
    backup_dir(data_dir).join(kind.dir_name())
}

/// Take a validated backup of `kind` into its managed directory and enforce
/// the retention policy. Returns the final backup path.
pub async fn backup_db(
    db: &Db,
    data_dir: &Path,
    kind: BackupKind,
    now: SystemTime,
) -> Result<PathBuf, DbError> {
    let dir = kind_dir(data_dir, kind);
    std::fs::create_dir_all(&dir)?;
    let dest = dir.join(format!("{}{}.db", kind.prefix(), unix_seconds(now)));
    create_verified_backup(db, &dest).await?;
    // Retention runs only after a backup is in place; failures here never
    // affect the running system.
    prune_backups(&dir, kind);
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

/// Backup taken before an offline restore replaces the database.
pub async fn backup_before_restore(
    db: &Db,
    data_dir: &Path,
    now: SystemTime,
) -> Result<PathBuf, DbError> {
    backup_db(db, data_dir, BackupKind::PreRestore, now).await
}

/// Take at most one daily backup for the UTC day `now` falls in. Returns
/// `None` when a daily backup for that day already exists.
pub async fn daily_backup(
    db: &Db,
    data_dir: &Path,
    now: SystemTime,
) -> Result<Option<PathBuf>, DbError> {
    let day = unix_seconds(now) / SECONDS_PER_DAY;
    if let Ok(entries) = std::fs::read_dir(kind_dir(data_dir, BackupKind::Daily)) {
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

/// Export a standalone backup file to an arbitrary path (`nastra admin
/// export`). Same VACUUM INTO + verify + atomic rename as managed backups,
/// but no directory bookkeeping and no retention.
pub async fn export_backup(db: &Db, dest: &Path) -> Result<(), DbError> {
    create_verified_backup(db, dest).await
}

/// Snapshot the database into `dest` via a temporary file in the same
/// directory, verify the snapshot, then rename it into place. On any failure
/// the temporary file is removed and `dest` is left untouched.
pub async fn create_verified_backup(db: &Db, dest: &Path) -> Result<(), DbError> {
    let dir = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| DbError::InvalidPath(dest.display().to_string()))?;
    std::fs::create_dir_all(dir)?;
    let stem = dest
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("backup");
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    // Temporary file next to the destination: same filesystem, so the final
    // rename is atomic.
    let tmp = dir.join(format!(".{stem}-{}-{nanos}.tmp", std::process::id()));
    if let Err(e) = vacuum_into(db, &tmp).await {
        remove_tmp_files(&tmp);
        return Err(e);
    }
    if let Err(e) = verify_backup_file(&tmp).await {
        remove_tmp_files(&tmp);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&tmp, dest) {
        remove_tmp_files(&tmp);
        return Err(e.into());
    }
    Ok(())
}

/// `VACUUM INTO` the live database into `tmp` (which must not exist).
async fn vacuum_into(db: &Db, tmp: &Path) -> Result<(), DbError> {
    let tmp_str = tmp
        .to_str()
        .ok_or_else(|| DbError::InvalidPath(tmp.display().to_string()))?;
    // Single quotes are doubled per SQL string literal rules.
    let escaped = tmp_str.replace('\'', "''");
    let conn = db.conn().await;
    conn.execute(&format!("VACUUM INTO '{escaped}'"), ())
        .await?;
    Ok(())
}

/// Reopen a backup file and prove it is a readable, consistent database.
/// Used before a backup is renamed into place and before a restore is planned.
pub async fn verify_backup_file(path: &Path) -> Result<(), DbError> {
    let path_str = path
        .to_str()
        .ok_or_else(|| DbError::InvalidPath(path.display().to_string()))?
        .to_string();
    let database = turso::Builder::new_local(&path_str)
        .build()
        .await
        .map_err(DbError::Turso)?;
    let conn = database.connect().map_err(DbError::Turso)?;
    // The schema must be readable. Each result set is fully consumed and
    // dropped before the next statement runs: turso refuses to checkpoint
    // while any statement is still active.
    let mut rows = conn
        .query("SELECT count(*) FROM sqlite_master", ())
        .await
        .map_err(DbError::Turso)?;
    while rows.next().await.map_err(DbError::Turso)?.is_some() {}
    drop(rows);
    let mut rows = conn
        .query("PRAGMA integrity_check", ())
        .await
        .map_err(DbError::Turso)?;
    let outcome = match rows.next().await.map_err(DbError::Turso)? {
        Some(row) if super::text_col(&row, 0)?.eq_ignore_ascii_case("ok") => Ok(()),
        Some(row) => Err(DbError::Schema {
            version: 0,
            detail: format!("integrity check failed: {}", super::text_col(&row, 0)?),
        }),
        None => Err(DbError::Schema {
            version: 0,
            detail: "integrity check returned no result".into(),
        }),
    };
    drop(rows);
    outcome?;
    // Checkpoint so the main file alone is a complete snapshot; a clean close
    // removes the -wal/-shm sidecars, and leftovers are removed defensively.
    let mut rows = conn
        .query("PRAGMA wal_checkpoint(TRUNCATE)", ())
        .await
        .map_err(DbError::Turso)?;
    while rows.next().await.map_err(DbError::Turso)?.is_some() {}
    drop(conn);
    drop(database);
    remove_quietly(&sidecar(path, "-wal"));
    remove_quietly(&sidecar(path, "-shm"));
    Ok(())
}

/// SHA-256 fingerprint of a file, hex-encoded. The restore plan pins this so
/// `apply` can prove the backup file is unchanged since `plan`.
pub fn file_fingerprint(path: &Path) -> Result<String, DbError> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buf)?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// Delete backups beyond the retention limit, oldest first. Only files with
/// this kind's prefix count; only validated backups ever get those names, so
/// this never deletes a temporary file or another kind's backup.
fn prune_backups(dir: &Path, kind: BackupKind) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(u64, String, PathBuf)> = entries
        .flatten()
        .map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let ts = backup_timestamp(&name, kind).unwrap_or(0);
            (ts, name, e.path())
        })
        .filter(|(_, name, _)| kind.owns(name))
        .collect();
    files.sort();
    let keep = kind.retention();
    for (_, _, path) in files.iter().take(files.len().saturating_sub(keep)) {
        let _ = std::fs::remove_file(path);
    }
}

/// Timestamp encoded in a backup file name, if parseable.
fn backup_timestamp(name: &str, kind: BackupKind) -> Option<u64> {
    for prefix in kind.prefixes() {
        if let Some(rest) = name.strip_prefix(prefix)
            && let Some(ts) = rest.strip_suffix(".db").and_then(|s| s.parse::<u64>().ok())
        {
            return Some(ts);
        }
    }
    None
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

/// Remove a temporary backup file and its WAL sidecars, ignoring errors.
fn remove_tmp_files(tmp: &Path) {
    remove_quietly(tmp);
    remove_quietly(&sidecar(tmp, "-wal"));
    remove_quietly(&sidecar(tmp, "-shm"));
}

fn remove_quietly(path: &Path) {
    let _ = std::fs::remove_file(path);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::users::{NewUser, Role};
    use std::time::Duration;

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
        assert_eq!(
            backup.parent().unwrap(),
            kind_dir(dir.path(), BackupKind::Daily)
        );
        assert!(backup.exists());
        verify_backup_file(&backup).await.unwrap();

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

        let mut names: Vec<String> = std::fs::read_dir(kind_dir(dir.path(), BackupKind::Daily))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names.len(), 2);
        assert!(names.iter().all(|n| n.starts_with(DAILY_PREFIX)));
    }

    #[tokio::test]
    async fn pre_migration_backup_uses_its_own_directory() {
        let dir = tempfile::tempdir().unwrap();
        let db = seeded_db(dir.path()).await;
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let backup = backup_before_migration(&db, dir.path(), now).await.unwrap();
        assert_eq!(
            backup.parent().unwrap(),
            kind_dir(dir.path(), BackupKind::PreMigration)
        );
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

    #[tokio::test]
    async fn manual_backup_lives_in_daily_with_own_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let db = seeded_db(dir.path()).await;
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let backup = backup_db(&db, dir.path(), BackupKind::Manual, now)
            .await
            .unwrap();
        assert_eq!(
            backup.parent().unwrap(),
            kind_dir(dir.path(), BackupKind::Daily)
        );
        assert!(
            backup
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(MANUAL_PREFIX)
        );
        // A manual backup does not count as the automatic daily one.
        assert!(daily_backup(&db, dir.path(), now).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn retention_keeps_only_the_newest_of_each_kind() {
        let dir = tempfile::tempdir().unwrap();
        let db = seeded_db(dir.path()).await;
        let base = UNIX_EPOCH + Duration::from_secs(1_700_000_000);

        // Older validated backups than the retention limit, newest last.
        for i in 0..12 {
            let now = base + Duration::from_secs(i);
            backup_db(&db, dir.path(), BackupKind::PreMigration, now)
                .await
                .unwrap();
        }
        let kept: Vec<String> = std::fs::read_dir(kind_dir(dir.path(), BackupKind::PreMigration))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(kept.len(), PRE_MIGRATION_RETENTION);
        assert!(kept.iter().all(|n| n.starts_with(PRE_MIGRATION_PREFIX)));
        // The newest survived; the oldest was dropped.
        assert!(
            kept.iter()
                .any(|n| n.contains(&format!("{}{}", PRE_MIGRATION_PREFIX, 1_700_000_011)))
        );
        assert!(
            !kept
                .iter()
                .any(|n| n.contains(&format!("{}{}", PRE_MIGRATION_PREFIX, 1_700_000_000)))
        );

        // Daily retention counts manual backups too (shared directory).
        for i in 0..7 {
            let now = base + Duration::from_secs(i * 86_400 + 5);
            backup_db(&db, dir.path(), BackupKind::Daily, now)
                .await
                .unwrap();
        }
        for i in 0..3 {
            let now = base + Duration::from_secs(i * 86_400 + 6);
            backup_db(&db, dir.path(), BackupKind::Manual, now)
                .await
                .unwrap();
        }
        let daily: Vec<String> = std::fs::read_dir(kind_dir(dir.path(), BackupKind::Daily))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(daily.len(), DAILY_RETENTION);
    }

    #[tokio::test]
    async fn failed_backup_leaves_existing_backups_alone() {
        let dir = tempfile::tempdir().unwrap();
        let db = seeded_db(dir.path()).await;
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let existing = backup_db(&db, dir.path(), BackupKind::Daily, now)
            .await
            .unwrap();

        // A regular file where the pre-migration directory should be: the
        // failing backup must not touch the existing one and must leave no
        // temporary file behind.
        std::fs::write(
            backup_dir(dir.path()).join(PRE_MIGRATION_DIR_NAME),
            b"blocked",
        )
        .unwrap();
        assert!(backup_before_migration(&db, dir.path(), now).await.is_err());

        assert!(existing.exists());
        verify_backup_file(&existing).await.unwrap();
        let daily: Vec<String> = std::fs::read_dir(kind_dir(dir.path(), BackupKind::Daily))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            daily,
            vec![existing.file_name().unwrap().to_string_lossy().into_owned()]
        );
    }

    #[tokio::test]
    async fn verify_rejects_a_file_that_is_not_a_database() {
        let dir = tempfile::tempdir().unwrap();
        let junk = dir.path().join("junk.db");
        std::fs::write(&junk, vec![0xABu8; 4096]).unwrap();
        assert!(verify_backup_file(&junk).await.is_err());
    }

    #[tokio::test]
    async fn export_writes_a_valid_backup_to_any_path() {
        let dir = tempfile::tempdir().unwrap();
        let db = seeded_db(dir.path()).await;
        let dest = dir.path().join("exports").join("snapshot.db");
        export_backup(&db, &dest).await.unwrap();
        assert!(dest.exists());
        verify_backup_file(&dest).await.unwrap();
        let reopened = Db::open(&dest).await.unwrap();
        assert!(reopened.user_by_name("admin").await.unwrap().is_some());
    }

    #[test]
    fn fingerprint_is_stable_sha256_of_file_content() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f.bin");
        std::fs::write(&path, b"nastra").unwrap();
        let fp = file_fingerprint(&path).unwrap();
        assert_eq!(
            fp,
            "ddb4fa5c0a536462857e8603cd508dc27cdd80ac09197840af3f530ee719f380"
        );
    }
}
