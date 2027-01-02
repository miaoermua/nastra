//! Backup creation, retention and listing (`docs/features.md`
//! "备份与恢复").
//!
//! Every backup is a `.tar.zst` archive (see [`super::archive`]): a database
//! snapshot produced by `VACUUM INTO` into a temporary file next to the
//! destination, verified by reopening it, packed together with the config
//! tree, the certificate directory and a manifest, then atomically renamed
//! into place. A failed backup is removed and never touches existing
//! backups. Archives live under `<data_dir>/backups/` in per-kind
//! subdirectories with per-kind retention (`docs/features.md` "保留策略"):
//! `daily/` keeps the newest 7, `pre-migration/` the newest 10,
//! `pre-restore/` the newest 5. Manual backups (`nastra admin backup`, the
//! panel button) write into `daily/` under their own prefix and share the
//! daily retention.
//!
//! This module also holds the auto-backup settings (`backup.auto_enabled`,
//! `backup.time` in the settings table) and the pure due-check the scheduler
//! in `nastra-web` calls every half minute.

use super::archive::{ArchivePaths, write_archive};
use super::{Db, DbError, unix_seconds};
use serde::{Deserialize, Serialize};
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

/// How many validated backups of each kind are kept (`docs/features.md`).
/// Manual backups live in `daily/` and share the daily retention.
pub const DAILY_RETENTION: usize = 7;
pub const PRE_MIGRATION_RETENTION: usize = 10;
pub const PRE_RESTORE_RETENTION: usize = 5;

/// Settings key: whether the daily backup runs automatically.
pub const SETTING_AUTO_ENABLED: &str = "backup.auto_enabled";
/// Settings key: local time of the daily backup, `HH:MM`.
pub const SETTING_TIME: &str = "backup.time";
/// Default local time of the daily backup.
pub const DEFAULT_BACKUP_TIME: &str = "03:00";

pub const SECONDS_PER_DAY: u64 = 86_400;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupKind {
    Daily,
    /// `nastra admin backup` without a path and the panel's manual backup;
    /// stored in `daily/`.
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

    /// Stable name used in archive manifests and API responses.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Daily => "daily",
            Self::Manual => "manual",
            Self::PreMigration => "pre-migration",
            Self::PreRestore => "pre-restore",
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

    /// Every kind, in directory order.
    pub const ALL: [BackupKind; 3] = [
        BackupKind::Daily,
        BackupKind::PreMigration,
        BackupKind::PreRestore,
    ];

    /// Kind named by a backup file name, from its prefix.
    pub fn from_file_name(name: &str) -> Option<Self> {
        [
            Self::Daily,
            Self::Manual,
            Self::PreMigration,
            Self::PreRestore,
        ]
        .into_iter()
        .find(|kind| name.starts_with(kind.prefix()))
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

/// Archive file name of a backup: `<prefix><unix seconds>.tar.zst`.
pub fn archive_file_name(kind: BackupKind, now: SystemTime) -> String {
    format!(
        "{}{}.{}",
        kind.prefix(),
        unix_seconds(now),
        super::archive::ARCHIVE_EXTENSION
    )
}

/// `<data_dir>/backups`
pub fn backup_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(BACKUP_DIR_NAME)
}

/// `<data_dir>/backups/<kind dir>`
pub fn kind_dir(data_dir: &Path, kind: BackupKind) -> PathBuf {
    backup_dir(data_dir).join(kind.dir_name())
}

/// One managed backup archive on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupFile {
    /// File name, e.g. `nastra-daily-1700000000.tar.zst`.
    pub name: String,
    pub kind: BackupKind,
    /// Absolute or data-dir-relative path of the file on disk.
    pub path: PathBuf,
    pub size: u64,
    /// Creation time parsed from the file name (0 when unparseable).
    pub created_at: u64,
}

/// Every managed backup across the per-kind directories, newest first.
pub fn list_backups(data_dir: &Path) -> Vec<BackupFile> {
    let mut backups = Vec::new();
    for kind in BackupKind::ALL {
        let dir = kind_dir(data_dir, kind);
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(file_kind) = BackupKind::from_file_name(&name) else {
                continue;
            };
            if !is_backup_file_name(&name) {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            backups.push(BackupFile {
                created_at: name_timestamp(&name).unwrap_or(0),
                name,
                kind: file_kind,
                path: entry.path(),
                size: meta.len(),
            });
        }
    }
    backups.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| a.name.cmp(&b.name))
    });
    backups
}

/// Look one managed backup up by name. The name must be exactly a file name
/// inside one of the managed directories — anything else (path separators,
/// `..`, unknown prefixes) simply is not in the list.
pub fn find_backup(data_dir: &Path, name: &str) -> Option<BackupFile> {
    if name.is_empty() || name.contains('/') || name.contains('\\') || name.contains('\0') {
        return None;
    }
    list_backups(data_dir).into_iter().find(|b| b.name == name)
}

/// Archive or legacy `.db` file name produced by this module.
fn is_backup_file_name(name: &str) -> bool {
    name.ends_with(&format!(".{}", super::archive::ARCHIVE_EXTENSION)) || name.ends_with(".db")
}

/// Timestamp encoded in a backup file name, if parseable.
fn name_timestamp(name: &str) -> Option<u64> {
    let kind = BackupKind::from_file_name(name)?;
    backup_timestamp(name, kind)
}

/// Take a validated archive of `kind` into its managed directory and enforce
/// the retention policy. Returns the final archive path.
pub async fn backup_db(
    db: &Db,
    data_dir: &Path,
    kind: BackupKind,
    now: SystemTime,
) -> Result<PathBuf, DbError> {
    backup_db_with(db, data_dir, kind, now, &ArchivePaths::from_env()).await
}

/// [`backup_db`] with explicit config/certificate sources (tests).
pub async fn backup_db_with(
    db: &Db,
    data_dir: &Path,
    kind: BackupKind,
    now: SystemTime,
    paths: &ArchivePaths,
) -> Result<PathBuf, DbError> {
    let dir = kind_dir(data_dir, kind);
    std::fs::create_dir_all(&dir)?;
    let dest = dir.join(archive_file_name(kind, now));
    write_archive(db, kind, &dest, now, paths).await?;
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
    backup_before_migration_with(db, data_dir, now, &ArchivePaths::from_env()).await
}

/// [`backup_before_migration`] with explicit config/certificate sources.
pub async fn backup_before_migration_with(
    db: &Db,
    data_dir: &Path,
    now: SystemTime,
    paths: &ArchivePaths,
) -> Result<PathBuf, DbError> {
    backup_db_with(db, data_dir, BackupKind::PreMigration, now, paths).await
}

/// Backup taken before an offline restore replaces the database. Full
/// archive: the config tree and the certificates it overwrites are covered
/// too.
pub async fn backup_before_restore(
    db: &Db,
    data_dir: &Path,
    now: SystemTime,
) -> Result<PathBuf, DbError> {
    backup_before_restore_with(db, data_dir, now, &ArchivePaths::from_env()).await
}

/// [`backup_before_restore`] with explicit config/certificate sources.
pub async fn backup_before_restore_with(
    db: &Db,
    data_dir: &Path,
    now: SystemTime,
    paths: &ArchivePaths,
) -> Result<PathBuf, DbError> {
    backup_db_with(db, data_dir, BackupKind::PreRestore, now, paths).await
}

/// Whether a daily backup for the local day `now` falls in already exists.
/// Only `nastra-daily-*` archives count — manual backups never stand in for
/// the automatic one (`docs/features.md`).
pub fn daily_backup_exists_for(data_dir: &Path, now: SystemTime) -> bool {
    let today = local_clock(now).date();
    let Ok(entries) = std::fs::read_dir(kind_dir(data_dir, BackupKind::Daily)) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with(DAILY_PREFIX) {
            return false;
        }
        let Some(ts) = backup_timestamp(&name, BackupKind::Daily) else {
            return false;
        };
        local_clock(UNIX_EPOCH + std::time::Duration::from_secs(ts)).date() == today
    })
}

/// Take at most one daily backup for the local day `now` falls in. Returns
/// `None` when today's daily backup already exists.
pub async fn daily_backup(
    db: &Db,
    data_dir: &Path,
    now: SystemTime,
) -> Result<Option<PathBuf>, DbError> {
    daily_backup_with(db, data_dir, now, &ArchivePaths::from_env()).await
}

/// [`daily_backup`] with explicit config/certificate sources.
pub async fn daily_backup_with(
    db: &Db,
    data_dir: &Path,
    now: SystemTime,
    paths: &ArchivePaths,
) -> Result<Option<PathBuf>, DbError> {
    if daily_backup_exists_for(data_dir, now) {
        return Ok(None);
    }
    Ok(Some(
        backup_db_with(db, data_dir, BackupKind::Daily, now, paths).await?,
    ))
}

/// Export a standalone archive to an arbitrary path (`nastra admin export`).
/// Same archive writer and verification as managed backups, but no directory
/// bookkeeping and no retention.
pub async fn export_backup(db: &Db, dest: &Path) -> Result<(), DbError> {
    export_backup_with(db, dest, SystemTime::now(), &ArchivePaths::from_env()).await
}

/// [`export_backup`] with an explicit time and config/certificate sources.
pub async fn export_backup_with(
    db: &Db,
    dest: &Path,
    now: SystemTime,
    paths: &ArchivePaths,
) -> Result<(), DbError> {
    write_archive(db, BackupKind::Manual, dest, now, paths).await?;
    Ok(())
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
    if let Err(e) = snapshot_db(db, &tmp).await {
        remove_tmp_files(&tmp);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&tmp, dest) {
        remove_tmp_files(&tmp);
        return Err(e.into());
    }
    Ok(())
}

/// Snapshot the database into `dest` (which must not exist) and prove it is
/// readable. `dest` stays in place on success and is removed on failure.
async fn snapshot_db(db: &Db, dest: &Path) -> Result<(), DbError> {
    if let Err(e) = vacuum_into(db, dest).await {
        remove_tmp_files(dest);
        return Err(e);
    }
    if let Err(e) = verify_backup_file(dest).await {
        remove_tmp_files(dest);
        return Err(e);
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

/// Reopen a database file and prove it is a readable, consistent database.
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
/// this never deletes a temporary file or another kind's backup. Legacy `.db`
/// backups are counted and pruned alongside the archives.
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

/// Timestamp encoded in a backup file name, if parseable. Both the archive
/// suffix and the legacy `.db` suffix are recognised so old backups keep
/// counting toward retention after the switch to archives.
fn backup_timestamp(name: &str, kind: BackupKind) -> Option<u64> {
    let archive_suffix = format!(".{}", super::archive::ARCHIVE_EXTENSION);
    for prefix in kind.prefixes() {
        if let Some(rest) = name.strip_prefix(prefix) {
            for suffix in [archive_suffix.as_str(), ".db"] {
                if let Some(ts) = rest
                    .strip_suffix(suffix)
                    .and_then(|s| s.parse::<u64>().ok())
                {
                    return Some(ts);
                }
            }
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

/* ── Auto-backup settings and scheduling ──────────────────────────────── */

/// Effective auto-backup settings (`docs/features.md` "备份与恢复").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupSettings {
    /// Take the daily backup automatically.
    pub auto_enabled: bool,
    /// Local time of day the daily backup runs, `HH:MM`.
    pub time: String,
}

impl Default for BackupSettings {
    fn default() -> Self {
        Self {
            auto_enabled: true,
            time: DEFAULT_BACKUP_TIME.to_string(),
        }
    }
}

/// Parse a `HH:MM` local time of day. Anything else (wrong shape, hour ≥ 24,
/// minute ≥ 60, non-digits) is rejected so a typo cannot silently disable the
/// schedule.
pub fn parse_backup_time(value: &str) -> Option<(u32, u32)> {
    let (hour, minute) = value.split_once(':')?;
    if hour.len() != 2 || minute.len() != 2 {
        return None;
    }
    if !hour.chars().all(|c| c.is_ascii_digit()) || !minute.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let hour: u32 = hour.parse().ok()?;
    let minute: u32 = minute.parse().ok()?;
    (hour < 24 && minute < 60).then_some((hour, minute))
}

/// Local wall-clock reading of an instant, used by the daily-backup check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalClock {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
}

impl LocalClock {
    /// Local calendar date, used to enforce one daily backup per local day.
    pub fn date(self) -> (i32, u32, u32) {
        (self.year, self.month, self.day)
    }

    /// Whether the local time of day has reached `hour:minute`.
    pub fn at_or_after(self, hour: u32, minute: u32) -> bool {
        (self.hour, self.minute) >= (hour, minute)
    }
}

/// Local wall-clock reading of `time` in the host time zone (`chrono::Local`,
/// which honours `TZ`).
pub fn local_clock(time: SystemTime) -> LocalClock {
    use chrono::{DateTime, Datelike, Local, Timelike};
    let local: DateTime<Local> = time.into();
    LocalClock {
        year: local.year(),
        month: local.month(),
        day: local.day(),
        hour: local.hour(),
        minute: local.minute(),
    }
}

/// Whether the daily backup is due at a given local wall-clock reading:
/// auto-backup enabled, the configured time reached, and no daily backup for
/// today's local date yet. A process that was down at the scheduled time
/// catches up on its first check after it comes up, because the check only
/// asks "time reached and nothing today".
pub fn due_at(clock: LocalClock, settings: &BackupSettings, has_backup_today: bool) -> bool {
    if !settings.auto_enabled || has_backup_today {
        return false;
    }
    match parse_backup_time(&settings.time) {
        Some((hour, minute)) => clock.at_or_after(hour, minute),
        // A stored value that does not parse never schedules a backup.
        None => false,
    }
}

/// [`due_at`] for a concrete instant.
pub fn daily_backup_due(
    now: SystemTime,
    settings: &BackupSettings,
    has_backup_today: bool,
) -> bool {
    due_at(local_clock(now), settings, has_backup_today)
}

impl Db {
    /// Stored auto-backup settings. Unset keys keep the documented defaults
    /// (enabled, `03:00` local); a stored time that does not parse falls back
    /// to the default rather than silently skipping backups.
    pub async fn backup_settings(&self) -> Result<BackupSettings, DbError> {
        let auto_enabled = self
            .get_setting(SETTING_AUTO_ENABLED)
            .await?
            .map(|v| v != "false")
            .unwrap_or(true);
        let time = self
            .get_setting(SETTING_TIME)
            .await?
            .filter(|v| parse_backup_time(v).is_some())
            .unwrap_or_else(|| DEFAULT_BACKUP_TIME.to_string());
        Ok(BackupSettings { auto_enabled, time })
    }

    /// Store auto-backup settings; the time is validated first.
    pub async fn set_backup_settings(&self, settings: &BackupSettings) -> Result<(), DbError> {
        if parse_backup_time(&settings.time).is_none() {
            return Err(DbError::Invalid(format!(
                "backup time must be HH:MM, got {:?}",
                settings.time
            )));
        }
        self.set_setting(
            SETTING_AUTO_ENABLED,
            if settings.auto_enabled {
                "true"
            } else {
                "false"
            },
        )
        .await?;
        self.set_setting(SETTING_TIME, &settings.time).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::users::{NewUser, Role};
    use std::time::Duration;

    /// Archive sources that package nothing but the database, so tests never
    /// read the developer's own `/etc/nastra`.
    fn db_only() -> ArchivePaths {
        ArchivePaths::none()
    }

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
    async fn backup_archive_reopens_with_all_data() {
        let dir = tempfile::tempdir().unwrap();
        let db = seeded_db(dir.path()).await;
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);

        let backup = backup_db_with(&db, dir.path(), BackupKind::Daily, now, &db_only())
            .await
            .unwrap();
        assert_eq!(
            backup.parent().unwrap(),
            kind_dir(dir.path(), BackupKind::Daily)
        );
        assert_eq!(
            backup.file_name().unwrap().to_string_lossy(),
            "nastra-daily-1700000000.tar.zst"
        );
        assert!(backup.exists());

        // The archive holds a normal database that opens with the data
        // written before the copy.
        let staging = tempfile::tempdir().unwrap();
        let extracted = super::super::archive::extract_archive(&backup, staging.path()).unwrap();
        super::super::archive::verify_extracted(&extracted)
            .await
            .unwrap();
        let reopened = Db::open(&extracted.db_path).await.unwrap();
        assert!(reopened.pending_migrations().await.unwrap().is_empty());
        let user = reopened.user_by_name("admin").await.unwrap().unwrap();
        assert_eq!(user.password_hash, "hash");
    }

    #[tokio::test]
    async fn daily_backup_runs_at_most_once_per_local_day() {
        let dir = tempfile::tempdir().unwrap();
        let db = seeded_db(dir.path()).await;
        let day1 = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let later_same_day = day1 + Duration::from_secs(3_600);
        let next_day = day1 + Duration::from_secs(SECONDS_PER_DAY);

        assert!(
            daily_backup_with(&db, dir.path(), day1, &db_only())
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            daily_backup_with(&db, dir.path(), later_same_day, &db_only())
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            daily_backup_with(&db, dir.path(), next_day, &db_only())
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            daily_backup_with(
                &db,
                dir.path(),
                next_day + Duration::from_secs(1),
                &db_only()
            )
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
        assert!(names.iter().all(|n| n.ends_with(".tar.zst")));
    }

    #[tokio::test]
    async fn pre_migration_backup_uses_its_own_directory() {
        let dir = tempfile::tempdir().unwrap();
        let db = seeded_db(dir.path()).await;
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let backup = backup_before_migration_with(&db, dir.path(), now, &db_only())
            .await
            .unwrap();
        assert_eq!(
            backup.parent().unwrap(),
            kind_dir(dir.path(), BackupKind::PreMigration)
        );
        assert!(
            backup
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(&format!("{PRE_MIGRATION_PREFIX}1700000000."))
        );
        let staging = tempfile::tempdir().unwrap();
        let extracted = super::super::archive::extract_archive(&backup, staging.path()).unwrap();
        assert_eq!(extracted.manifest.kind, "pre-migration");
        let reopened = Db::open(&extracted.db_path).await.unwrap();
        assert!(reopened.user_by_name("admin").await.unwrap().is_some());
    }

    #[tokio::test]
    async fn manual_backup_lives_in_daily_with_own_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let db = seeded_db(dir.path()).await;
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let backup = backup_db_with(&db, dir.path(), BackupKind::Manual, now, &db_only())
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
        assert!(
            daily_backup_with(&db, dir.path(), now, &db_only())
                .await
                .unwrap()
                .is_some()
        );
    }

    #[tokio::test]
    async fn retention_keeps_only_the_newest_of_each_kind() {
        let dir = tempfile::tempdir().unwrap();
        let db = seeded_db(dir.path()).await;
        let base = UNIX_EPOCH + Duration::from_secs(1_700_000_000);

        // Older validated backups than the retention limit, newest last.
        for i in 0..12 {
            let now = base + Duration::from_secs(i);
            backup_db_with(&db, dir.path(), BackupKind::PreMigration, now, &db_only())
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
        assert!(kept.iter().all(|n| n.ends_with(".tar.zst")));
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
            backup_db_with(&db, dir.path(), BackupKind::Daily, now, &db_only())
                .await
                .unwrap();
        }
        for i in 0..3 {
            let now = base + Duration::from_secs(i * 86_400 + 6);
            backup_db_with(&db, dir.path(), BackupKind::Manual, now, &db_only())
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
    async fn retention_also_prunes_legacy_db_backups() {
        let dir = tempfile::tempdir().unwrap();
        let db = seeded_db(dir.path()).await;
        let base = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let daily_dir = kind_dir(dir.path(), BackupKind::Daily);
        std::fs::create_dir_all(&daily_dir).unwrap();
        // Seven legacy `.db` backups fill the retention window.
        for i in 0..DAILY_RETENTION as u64 {
            std::fs::write(
                daily_dir.join(format!("{}{}.db", DAILY_PREFIX, 1_600_000_000 + i)),
                b"legacy",
            )
            .unwrap();
        }
        let backup = backup_db_with(&db, dir.path(), BackupKind::Daily, base, &db_only())
            .await
            .unwrap();
        let mut names: Vec<String> = std::fs::read_dir(&daily_dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names.len(), DAILY_RETENTION);
        // The oldest legacy backup was evicted, the newest archive kept.
        assert!(!names.contains(&format!("{}{}.db", DAILY_PREFIX, 1_600_000_000)));
        assert!(names.contains(&backup.file_name().unwrap().to_string_lossy().into_owned()));
    }

    #[tokio::test]
    async fn failed_backup_leaves_existing_backups_alone() {
        let dir = tempfile::tempdir().unwrap();
        let db = seeded_db(dir.path()).await;
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let existing = backup_db_with(&db, dir.path(), BackupKind::Daily, now, &db_only())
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
        assert!(
            backup_before_migration_with(&db, dir.path(), now, &db_only())
                .await
                .is_err()
        );

        assert!(existing.exists());
        super::super::archive::verify_archive(&existing)
            .await
            .unwrap();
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
    async fn a_failed_archive_leaves_no_temporary_files() {
        let dir = tempfile::tempdir().unwrap();
        let db = seeded_db(dir.path()).await;
        // The destination's directory is not writable, so the archive cannot
        // be written at all.
        let readonly = dir.path().join("ro");
        std::fs::create_dir_all(&readonly).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&readonly, std::fs::Permissions::from_mode(0o500)).unwrap();
        }
        let dest = readonly.join("nastra-manual-1.tar.zst");
        let result = export_backup_with(
            &db,
            &dest,
            UNIX_EPOCH + Duration::from_secs(1_700_000_000),
            &db_only(),
        )
        .await;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&readonly, std::fs::Permissions::from_mode(0o700));
        }
        // Running as root (CI containers) ignores the permission bits.
        if result.is_err() {
            assert!(!dest.exists());
            let leftovers: Vec<String> = std::fs::read_dir(&readonly)
                .unwrap()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            assert!(leftovers.is_empty(), "leftovers: {leftovers:?}");
        }
    }

    #[tokio::test]
    async fn verify_rejects_a_file_that_is_not_a_database() {
        let dir = tempfile::tempdir().unwrap();
        let junk = dir.path().join("junk.db");
        std::fs::write(&junk, vec![0xABu8; 4096]).unwrap();
        assert!(verify_backup_file(&junk).await.is_err());
    }

    #[tokio::test]
    async fn export_writes_a_valid_archive_to_any_path() {
        let dir = tempfile::tempdir().unwrap();
        let db = seeded_db(dir.path()).await;
        let dest = dir.path().join("exports").join("snapshot.tar.zst");
        export_backup_with(
            &db,
            &dest,
            UNIX_EPOCH + Duration::from_secs(1_700_000_000),
            &db_only(),
        )
        .await
        .unwrap();
        assert!(dest.exists());
        let manifest = super::super::archive::verify_archive(&dest).await.unwrap();
        assert_eq!(manifest.kind, "manual");
        let staging = tempfile::tempdir().unwrap();
        let extracted = super::super::archive::extract_archive(&dest, staging.path()).unwrap();
        let reopened = Db::open(&extracted.db_path).await.unwrap();
        assert!(reopened.user_by_name("admin").await.unwrap().is_some());
    }

    #[tokio::test]
    async fn listing_reports_kind_size_and_creation_time_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        let db = seeded_db(dir.path()).await;
        let base = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        backup_db_with(&db, dir.path(), BackupKind::Daily, base, &db_only())
            .await
            .unwrap();
        backup_db_with(
            &db,
            dir.path(),
            BackupKind::PreRestore,
            base + Duration::from_secs(10),
            &db_only(),
        )
        .await
        .unwrap();
        backup_db_with(
            &db,
            dir.path(),
            BackupKind::Manual,
            base + Duration::from_secs(5),
            &db_only(),
        )
        .await
        .unwrap();
        // Junk that is not a managed backup is ignored.
        std::fs::write(
            kind_dir(dir.path(), BackupKind::Daily).join("notes.txt"),
            b"x",
        )
        .unwrap();

        let list = list_backups(dir.path());
        assert_eq!(
            list.iter().map(|b| b.kind).collect::<Vec<_>>(),
            vec![
                BackupKind::PreRestore,
                BackupKind::Manual,
                BackupKind::Daily
            ]
        );
        assert_eq!(list[0].created_at, 1_700_000_010);
        assert_eq!(
            list[0].name,
            "nastra-pre-restore-1700000010.tar.zst".to_string()
        );
        assert!(list.iter().all(|b| b.size > 0));
        assert_eq!(
            find_backup(dir.path(), &list[1].name).map(|b| b.kind),
            Some(BackupKind::Manual)
        );
        // Path-shaped names and names that are not on disk never resolve.
        assert!(find_backup(dir.path(), "../daily/nastra-daily-1700000000.tar.zst").is_none());
        assert!(find_backup(dir.path(), "nastra-daily-1600000000.tar.zst").is_none());
        assert!(find_backup(dir.path(), "").is_none());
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

    #[test]
    fn backup_time_parsing_accepts_only_hh_mm() {
        assert_eq!(parse_backup_time("03:00"), Some((3, 0)));
        assert_eq!(parse_backup_time("23:59"), Some((23, 59)));
        assert_eq!(parse_backup_time("00:00"), Some((0, 0)));
        for bad in [
            "24:00", "03:60", "3:00", "03:0", "0300", "03:00:00", "", "ab:cd", "-1:00",
        ] {
            assert_eq!(parse_backup_time(bad), None, "{bad:?} should be rejected");
        }
    }

    #[test]
    fn due_check_respects_enabled_time_and_todays_backup() {
        let clock = |hour, minute| LocalClock {
            year: 2024,
            month: 3,
            day: 5,
            hour,
            minute,
        };
        let settings = BackupSettings {
            auto_enabled: true,
            time: "03:00".into(),
        };
        assert!(!due_at(clock(2, 59), &settings, false));
        assert!(due_at(clock(3, 0), &settings, false));
        // A process that was down at 03:00 catches up when it comes up.
        assert!(due_at(clock(11, 30), &settings, false));
        // …but only once per local day.
        assert!(!due_at(clock(11, 30), &settings, true));
        assert!(!due_at(clock(3, 0), &settings, true));

        let disabled = BackupSettings {
            auto_enabled: false,
            time: "03:00".into(),
        };
        assert!(!due_at(clock(11, 30), &disabled, false));

        let broken = BackupSettings {
            auto_enabled: true,
            time: "nonsense".into(),
        };
        assert!(!due_at(clock(11, 30), &broken, false));

        let midnight = BackupSettings {
            auto_enabled: true,
            time: "00:00".into(),
        };
        assert!(due_at(clock(0, 0), &midnight, false));
        assert!(!due_at(clock(23, 59), &midnight, true));

        let late = BackupSettings {
            auto_enabled: true,
            time: "23:30".into(),
        };
        assert!(!due_at(clock(23, 29), &late, false));
        assert!(due_at(clock(23, 30), &late, false));
    }

    #[tokio::test]
    async fn backup_settings_default_enable_at_three_and_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let db = seeded_db(dir.path()).await;
        assert_eq!(
            db.backup_settings().await.unwrap(),
            BackupSettings::default()
        );
        assert!(db.backup_settings().await.unwrap().auto_enabled);
        assert_eq!(db.backup_settings().await.unwrap().time, "03:00");

        db.set_backup_settings(&BackupSettings {
            auto_enabled: false,
            time: "22:15".into(),
        })
        .await
        .unwrap();
        let stored = db.backup_settings().await.unwrap();
        assert!(!stored.auto_enabled);
        assert_eq!(stored.time, "22:15");
        assert_eq!(
            db.get_setting(SETTING_AUTO_ENABLED)
                .await
                .unwrap()
                .as_deref(),
            Some("false")
        );
        assert_eq!(
            db.get_setting(SETTING_TIME).await.unwrap().as_deref(),
            Some("22:15")
        );

        // An invalid time is refused and nothing is written.
        let error = db
            .set_backup_settings(&BackupSettings {
                auto_enabled: true,
                time: "25:00".into(),
            })
            .await
            .unwrap_err();
        assert!(error.to_string().contains("HH:MM"), "{error}");
        assert_eq!(db.backup_settings().await.unwrap().time, "22:15");

        // A hand-edited garbage value in the table falls back to the default.
        db.set_setting(SETTING_TIME, "whenever").await.unwrap();
        assert_eq!(
            db.backup_settings().await.unwrap().time,
            DEFAULT_BACKUP_TIME
        );
    }
}
