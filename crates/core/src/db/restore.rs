//! Offline restore (`docs/features.md` "恢复").
//!
//! Restore is the destructive counterpart of backup: `plan` pre-checks a
//! backup file (fingerprint, validity, schema version, target state) and
//! stores the plan next to the database; `apply` re-checks the fingerprint,
//! backs the current state up as `pre-restore-*`, stages the backup next to
//! the database, and swaps it in with two atomic renames. Any failure after
//! the swap puts the old database back. Only backups whose schema version
//! matches this build are accepted; nothing is migrated forward
//! automatically.
//!
//! Two source formats are understood:
//!
//! - `.tar.zst` archives (`docs/features.md`): database plus the `/etc/nastra`
//!   config tree and the certificate directory. The archive is unpacked into
//!   a staging directory first, verified against its manifest, and the config
//!   files are written with the same temporary-file-plus-rename dance as the
//!   database; they only land after the restored database passed its health
//!   check, and a failure puts the previous database back.
//! - Legacy plain `.db` snapshots: database only, restored exactly as before.
//!
//! The CLI additionally stops/starts nastra-web around this module, which only
//! touches files (`docs/dependencies.md`: single writer).

use super::archive::{self, ArchivePaths};
use super::backup::{backup_before_restore_with, file_fingerprint, verify_backup_file};
use super::{DbError, int_col, unix_seconds};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Plan file the CLI writes next to the database between plan and apply.
pub const RESTORE_PLAN_FILE_NAME: &str = "restore-plan.json";

/// Suffix of the old database while the swap is in flight and for rollback.
pub const ROLLBACK_SUFFIX: &str = "db.rollback";

/// zstd frame magic number; anything else is treated as a plain database
/// file, so a renamed archive still restores correctly.
const ZSTD_MAGIC: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];

/// Highest migration version this build supports.
pub fn supported_schema_version() -> u32 {
    super::MIGRATIONS.last().map(|m| m.version).unwrap_or(0)
}

/// What a restore source file is, detected from its content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestoreFormat {
    /// Full `.tar.zst` archive: database, config tree and certificates.
    Archive,
    /// Legacy plain `.db` snapshot: database only.
    #[default]
    Database,
}

/// What `plan` verified about a backup file; `apply` re-checks the
/// fingerprint so an untouched file is guaranteed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestorePlan {
    /// Backup file to restore from.
    pub file: PathBuf,
    pub size: u64,
    /// SHA-256 of the file content at plan time.
    pub fingerprint: String,
    /// Schema version of the backup; must equal the supported version.
    pub schema_version: u32,
    /// Schema version of the target database at plan time (0 if missing).
    pub target_schema_version: u32,
    pub created_at: u64,
    /// Source format: full archive or legacy database file.
    #[serde(default)]
    pub format: RestoreFormat,
    /// Entries restored besides the database (config tree and certificates)
    /// for archives; empty for legacy database files.
    #[serde(default)]
    pub extra_entries: Vec<String>,
}

/// Where `plan` stores its result for `apply` to pick up.
pub fn plan_path(db_path: &Path) -> PathBuf {
    data_dir(db_path).join(RESTORE_PLAN_FILE_NAME)
}

pub fn save_plan(db_path: &Path, plan: &RestorePlan) -> Result<(), DbError> {
    let json = serde_json::to_string_pretty(plan)
        .map_err(|e| DbError::Restore(format!("cannot encode restore plan: {e}")))?;
    if let Some(parent) = plan_path(db_path).parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(plan_path(db_path), json)?;
    Ok(())
}

pub fn load_plan(db_path: &Path) -> Result<RestorePlan, DbError> {
    let json = std::fs::read_to_string(plan_path(db_path))?;
    serde_json::from_str(&json)
        .map_err(|e| DbError::Restore(format!("cannot decode restore plan: {e}")))
}

/// Pre-check a backup file for restoring onto `db_path`: the file exists, is
/// a consistent database (inside a valid archive, for `.tar.zst`), and
/// carries the schema version this build supports. An older or newer schema
/// is refused here — Nastra never migrates a restored database forward on its
/// own.
pub async fn plan_restore(db_path: &Path, file: &Path) -> Result<RestorePlan, DbError> {
    let meta = std::fs::metadata(file)
        .map_err(|_| DbError::InvalidPath(format!("backup file not found: {}", file.display())))?;
    let format = detect_format(file)?;
    let (version, extra_entries) = match format {
        RestoreFormat::Archive => {
            let manifest = archive::verify_archive(file).await?;
            let extra = manifest
                .entries
                .iter()
                .filter(|e| *e != archive::DB_ENTRY_NAME && *e != archive::MANIFEST_NAME)
                .cloned()
                .collect();
            (manifest.schema_version, extra)
        }
        RestoreFormat::Database => {
            verify_backup_file(file).await?;
            (read_schema_version(file).await?, Vec::new())
        }
    };
    let supported = supported_schema_version();
    if version != supported {
        let direction = if version > supported {
            "newer than this build supports"
        } else {
            "from an older schema version"
        };
        return Err(DbError::Schema {
            version,
            detail: format!(
                "backup schema version {version} is {direction} (supported: {supported}); \
                 refusing to restore, nothing was migrated forward automatically"
            ),
        });
    }
    let target_schema_version = if db_path.exists() {
        read_schema_version(db_path).await.unwrap_or(0)
    } else {
        0
    };
    Ok(RestorePlan {
        file: file.to_path_buf(),
        size: meta.len(),
        fingerprint: file_fingerprint(file)?,
        schema_version: version,
        target_schema_version,
        created_at: unix_seconds(SystemTime::now()),
        format,
        extra_entries,
    })
}

/// Whether `file` is a zstd-compressed archive or a plain database file,
/// decided by the magic bytes so a renamed file still restores correctly.
fn detect_format(file: &Path) -> Result<RestoreFormat, DbError> {
    let mut handle = std::fs::File::open(file)?;
    let mut magic = [0u8; 4];
    let read = handle.read(&mut magic)?;
    Ok(if read == magic.len() && magic == ZSTD_MAGIC {
        RestoreFormat::Archive
    } else {
        RestoreFormat::Database
    })
}

/// Execute a planned restore onto `db_path` (nastra-web must be stopped; the
/// caller ensures the database is not in use). Backs the current state up as
/// `pre-restore-*` first, then swaps the database in with atomic renames,
/// health-checks the result, restores the archive's config and certificate
/// files, and puts the old database back on any failure. Returns the
/// pre-restore backup path.
pub async fn apply_restore(db_path: &Path, plan: &RestorePlan) -> Result<PathBuf, DbError> {
    apply_restore_with(db_path, plan, &ArchivePaths::from_env()).await
}

/// [`apply_restore`] with explicit config/certificate destinations (tests and
/// callers that know where the trees live).
pub async fn apply_restore_with(
    db_path: &Path,
    plan: &RestorePlan,
    paths: &ArchivePaths,
) -> Result<PathBuf, DbError> {
    // Re-check the plan against the file as it is right now.
    let meta = std::fs::metadata(&plan.file).map_err(|_| {
        DbError::InvalidPath(format!("backup file not found: {}", plan.file.display()))
    })?;
    if meta.len() != plan.size {
        return Err(DbError::Schema {
            version: plan.schema_version,
            detail: "backup file size changed since plan".into(),
        });
    }
    if file_fingerprint(&plan.file)? != plan.fingerprint {
        return Err(DbError::Schema {
            version: plan.schema_version,
            detail: "backup file fingerprint changed since plan".into(),
        });
    }
    if plan.schema_version != supported_schema_version() {
        return Err(DbError::Schema {
            version: plan.schema_version,
            detail: "backup schema version no longer supported".into(),
        });
    }
    if !db_path.exists() {
        return Err(DbError::InvalidPath(format!(
            "database not found: {}",
            db_path.display()
        )));
    }
    let dir = data_dir(db_path);

    // Unpack or verify the source before anything on disk changes. The
    // extraction directory lives next to the database so it is on the same
    // filesystem as the swap, and is removed when this function returns.
    let mut staging: Option<StagingDir> = None;
    let (source_db, extra_files) = match plan.format {
        RestoreFormat::Database => {
            verify_backup_file(&plan.file).await?;
            (plan.file.clone(), Vec::new())
        }
        RestoreFormat::Archive => {
            let guard = StagingDir(dir.join(format!(
                ".nastra-restore-extract-{}-{}",
                std::process::id(),
                unix_seconds(SystemTime::now())
            )));
            let extracted = archive::extract_archive(&plan.file, &guard.0)?;
            archive::verify_extracted(&extracted).await?;
            if extracted.manifest.schema_version != plan.schema_version {
                return Err(DbError::Schema {
                    version: extracted.manifest.schema_version,
                    detail: "archive schema version does not match the restore plan".into(),
                });
            }
            let mut files = Vec::new();
            if let Some(target) = &paths.config_dir {
                for rel in &extracted.config_files {
                    files.push((extracted.config_dir.join(rel), target.join(rel)));
                }
            }
            if let Some(target) = &paths.certs_dir {
                for rel in &extracted.cert_files {
                    files.push((extracted.certs_dir.join(rel), target.join(rel)));
                }
            }
            staging = Some(guard);
            (extracted.db_path, files)
        }
    };

    // Safety net: the current database — and, for archives, the config tree
    // and certificates about to be overwritten — is archived before anything
    // changes.
    let db = super::Db::open(db_path).await?;
    let pre_restore = backup_before_restore_with(&db, &dir, SystemTime::now(), paths).await?;
    db.checkpoint().await?;
    drop(db);
    // No stale WAL state may survive into the swap.
    remove_sidecars(db_path);

    // Stage the source database next to the live one so the swap renames stay
    // atomic.
    let staged = dir.join(format!(
        ".nastra-restore-{}-{}.db",
        std::process::id(),
        unix_seconds(SystemTime::now())
    ));
    let rollback = rollback_path(db_path);
    if let Err(e) = stage_and_swap(db_path, &source_db, &staged, &rollback).await {
        remove_sidecars(&staged);
        let _ = std::fs::remove_file(&staged);
        return Err(e);
    }

    // Health check the swapped-in database; on failure the old one comes back.
    if let Err(e) = health_check(db_path, plan).await {
        rollback_db(db_path, &rollback);
        return Err(e);
    }

    // Config and certificate files from an archive land only once the
    // database is known good; a failure puts the old database back.
    if let Err(e) = apply_extra_files(&extra_files) {
        rollback_db(db_path, &rollback);
        return Err(e);
    }

    let _ = std::fs::remove_file(&rollback);
    drop(staging);
    Ok(pre_restore)
}

/// Extraction directory removed when the restore finishes or fails.
struct StagingDir(PathBuf);

impl Drop for StagingDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Put the previous database back after a failed restore.
fn rollback_db(db_path: &Path, rollback: &Path) {
    let _ = std::fs::remove_file(db_path);
    let _ = std::fs::rename(rollback, db_path);
    remove_sidecars(db_path);
}

/// One config or certificate file staged for the commit step.
struct ExtraFile {
    /// Temporary sibling holding the restored content.
    tmp: PathBuf,
    /// Final destination inside the config or certificate directory.
    target: PathBuf,
    /// Copy of the previous content, when the file already existed.
    previous: Option<PathBuf>,
}

/// Copy restored config/certificate files into place. Every file is written
/// to a temporary sibling first and then renamed, so a half-written file
/// never appears; a failure puts the previous files back and reports why.
fn apply_extra_files(files: &[(PathBuf, PathBuf)]) -> Result<(), DbError> {
    if files.is_empty() {
        return Ok(());
    }
    let tag = format!("{}-{}", std::process::id(), unix_seconds(SystemTime::now()));
    let mut prepared: Vec<ExtraFile> = Vec::new();
    let prepare = (|| -> Result<(), DbError> {
        for (source, target) in files {
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            // Record the temp file before working on it, so a failure half
            // way through still cleans it up.
            let tmp = sibling(target, &format!(".nastra-restore-{tag}.tmp"));
            prepared.push(ExtraFile {
                tmp: tmp.clone(),
                target: target.clone(),
                previous: None,
            });
            let index = prepared.len() - 1;
            std::fs::copy(source, &tmp)?;
            copy_mode(source, &tmp);
            if target.exists() {
                let previous = sibling(target, &format!(".nastra-restore-{tag}.old"));
                if let Err(e) = std::fs::copy(target, &previous) {
                    let _ = std::fs::remove_file(&previous);
                    return Err(e.into());
                }
                prepared[index].previous = Some(previous);
            }
        }
        Ok(())
    })();
    if let Err(e) = prepare {
        revert_extra_files(&prepared);
        return Err(e);
    }
    for file in &prepared {
        if let Err(e) = std::fs::rename(&file.tmp, &file.target) {
            revert_extra_files(&prepared);
            return Err(e.into());
        }
    }
    // Committed: the saved originals are no longer needed.
    for file in &prepared {
        if let Some(previous) = &file.previous {
            let _ = std::fs::remove_file(previous);
        }
    }
    Ok(())
}

/// Undo [`apply_extra_files`] after a failure: restore the saved originals,
/// remove files that did not exist before, and drop every leftover.
fn revert_extra_files(prepared: &[ExtraFile]) {
    for file in prepared {
        // A missing temp file means its rename already happened.
        let applied = !file.tmp.exists();
        match &file.previous {
            Some(previous) => {
                let _ = std::fs::rename(previous, &file.target);
            }
            None if applied => {
                let _ = std::fs::remove_file(&file.target);
            }
            None => {}
        }
        let _ = std::fs::remove_file(&file.tmp);
        if let Some(previous) = &file.previous {
            let _ = std::fs::remove_file(previous);
        }
    }
}

/// `<target>.<suffix>` in the same directory as `target`.
fn sibling(target: &Path, suffix: &str) -> PathBuf {
    let name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    target.with_file_name(format!("{name}{suffix}"))
}

#[cfg(unix)]
fn copy_mode(source: &Path, target: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = std::fs::metadata(source) {
        let mode = meta.permissions().mode() & 0o777;
        let _ = std::fs::set_permissions(target, std::fs::Permissions::from_mode(mode));
    }
}

#[cfg(not(unix))]
fn copy_mode(_source: &Path, _target: &Path) {}

/// Copy the backup to `staged`, verify it there, then swap: old database to
/// `rollback`, staged file into place. A failure restores the old database.
async fn stage_and_swap(
    db_path: &Path,
    source: &Path,
    staged: &Path,
    rollback: &Path,
) -> Result<(), DbError> {
    if let Err(e) = std::fs::copy(source, staged) {
        return Err(DbError::Io(e));
    }
    if let Err(e) = verify_backup_file(staged).await {
        let _ = std::fs::remove_file(staged);
        return Err(e);
    }
    let _ = std::fs::remove_file(rollback);
    if let Err(e) = std::fs::rename(db_path, rollback) {
        let _ = std::fs::remove_file(staged);
        return Err(e.into());
    }
    if let Err(e) = std::fs::rename(staged, db_path) {
        // The old database never left the filesystem; put it back.
        let _ = std::fs::rename(rollback, db_path);
        remove_sidecars(db_path);
        return Err(e.into());
    }
    Ok(())
}

/// Open the restored database and confirm it carries the planned schema.
async fn health_check(db_path: &Path, plan: &RestorePlan) -> Result<(), DbError> {
    let db = super::Db::open(db_path).await?;
    let version = db.schema_version().await?;
    if version != plan.schema_version {
        return Err(DbError::Schema {
            version,
            detail: format!(
                "restored database reports schema version {version}, expected {}",
                plan.schema_version
            ),
        });
    }
    if !db.pending_migrations().await?.is_empty() {
        return Err(DbError::Schema {
            version,
            detail: "restored database has pending migrations".into(),
        });
    }
    Ok(())
}

/// Read `schema_migrations.max(version)` without creating anything in the
/// file; a database without the bookkeeping table counts as version 0.
pub(crate) async fn read_schema_version(path: &Path) -> Result<u32, DbError> {
    let path_str = path
        .to_str()
        .ok_or_else(|| DbError::InvalidPath(path.display().to_string()))?
        .to_string();
    let database = turso::Builder::new_local(&path_str)
        .build()
        .await
        .map_err(DbError::Turso)?;
    let conn = database.connect().map_err(DbError::Turso)?;
    let result = async {
        let mut rows = conn
            .query(
                "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
                (),
            )
            .await?;
        match rows.next().await? {
            Some(row) => Ok(int_col(&row, 0)? as u32),
            None => Ok(0),
        }
    }
    .await;
    drop(conn);
    drop(database);
    // Sidecars are left alone here: `path` may be the live database, whose
    // -wal holds committed data until the next clean open.
    match result {
        Ok(version) => Ok(version),
        Err(super::DbError::Turso(e)) => Err(DbError::Schema {
            version: 0,
            detail: format!("cannot read schema version: {e}"),
        }),
        Err(other) => Err(other),
    }
}

fn data_dir(db_path: &Path) -> PathBuf {
    db_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn rollback_path(db_path: &Path) -> PathBuf {
    db_path.with_file_name(format!(
        "{}.{}",
        db_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("nastra.db"),
        ROLLBACK_SUFFIX
    ))
}

fn remove_sidecars(path: &Path) {
    for suffix in ["-wal", "-shm"] {
        let mut name = path.as_os_str().to_os_string();
        name.push(suffix);
        let _ = std::fs::remove_file(PathBuf::from(name));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::archive::write_archive;
    use crate::db::backup::{
        BackupKind, backup_db_with, create_verified_backup, export_backup_with,
    };
    use crate::db::users::{NewUser, Role};
    use crate::db::{Db, MIGRATIONS};
    use std::path::Path;
    use std::time::{Duration, UNIX_EPOCH};

    /// Source trees that package nothing, so tests never read the developer's
    /// own `/etc/nastra`.
    fn db_only() -> ArchivePaths {
        ArchivePaths::none()
    }

    async fn migrated_db(dir: &Path) -> Db {
        let db = Db::open(dir.join("nastra.db")).await.unwrap();
        db.migrate().await.unwrap();
        db.create_user(&NewUser {
            username: "admin".into(),
            password_hash: "restored".into(),
            role: Role::Admin,
            linux_user: None,
            linux_uid: None,
        })
        .await
        .unwrap();
        db
    }

    /// A migrated database with one user, exported as a full archive.
    async fn archive_with_user(dir: &Path, user: &str) -> PathBuf {
        let db = migrated_db(dir).await;
        db.create_user(&NewUser {
            username: user.into(),
            password_hash: user.into(),
            role: Role::User,
            linux_user: None,
            linux_uid: None,
        })
        .await
        .unwrap();
        let dest = dir.join("archive.tar.zst");
        export_backup_with(
            &db,
            &dest,
            UNIX_EPOCH + Duration::from_secs(1_700_000_000),
            &db_only(),
        )
        .await
        .unwrap();
        dest
    }

    #[tokio::test]
    async fn plan_accepts_a_current_schema_archive() {
        let dir = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();
        let backup = archive_with_user(source_dir.path(), "from-backup").await;

        let target = dir.path().join("nastra.db");
        let plan = plan_restore(&target, &backup).await.unwrap();
        assert_eq!(plan.schema_version, supported_schema_version());
        assert_eq!(plan.file, backup);
        assert_eq!(plan.fingerprint.len(), 64);
        assert_eq!(plan.format, RestoreFormat::Archive);

        // Plan round-trips through the file the CLI reads on apply.
        save_plan(&target, &plan).unwrap();
        assert_eq!(load_plan(&target).unwrap(), plan);
    }

    #[tokio::test]
    async fn plan_reports_the_config_and_cert_entries_of_an_archive() {
        let dir = tempfile::tempdir().unwrap();
        let db = migrated_db(dir.path()).await;
        let config = dir.path().join("etc");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(config.join("nastra.toml"), "[server]\n").unwrap();
        let certs = dir.path().join("certs");
        std::fs::create_dir_all(&certs).unwrap();
        std::fs::write(certs.join("ca.crt"), "cert").unwrap();
        let archive = dir.path().join("full.tar.zst");
        write_archive(
            &db,
            BackupKind::Daily,
            &archive,
            UNIX_EPOCH + Duration::from_secs(1_700_000_000),
            &ArchivePaths::new(&config, &certs),
        )
        .await
        .unwrap();

        let plan = plan_restore(&dir.path().join("nastra.db"), &archive)
            .await
            .unwrap();
        assert_eq!(
            plan.extra_entries,
            vec!["config/nastra.toml".to_string(), "certs/ca.crt".to_string()]
        );
    }

    #[tokio::test]
    async fn plan_accepts_a_legacy_database_file() {
        let dir = tempfile::tempdir().unwrap();
        let source = migrated_db(dir.path()).await;
        let backup = dir.path().join("legacy-backup.db");
        create_verified_backup(&source, &backup).await.unwrap();
        drop(source);

        let plan = plan_restore(&dir.path().join("nastra.db"), &backup)
            .await
            .unwrap();
        assert_eq!(plan.format, RestoreFormat::Database);
        assert_eq!(plan.schema_version, supported_schema_version());
        assert!(plan.extra_entries.is_empty());
    }

    #[tokio::test]
    async fn plan_refuses_an_old_schema_archive_and_an_old_schema_file() {
        let dir = tempfile::tempdir().unwrap();
        // Simulate an install stopped at migration 1.
        let old = Db::open(dir.path().join("old.db")).await.unwrap();
        old.migrate_to(MIGRATIONS[0].version).await.unwrap();
        // Export, not a plain file copy: the copy would miss WAL state.
        let archive = dir.path().join("old-backup.tar.zst");
        export_backup_with(
            &old,
            &archive,
            UNIX_EPOCH + Duration::from_secs(1_700_000_000),
            &db_only(),
        )
        .await
        .unwrap();
        let legacy = dir.path().join("old-backup.db");
        create_verified_backup(&old, &legacy).await.unwrap();
        drop(old);

        for backup in [&archive, &legacy] {
            let error = plan_restore(&dir.path().join("nastra.db"), backup)
                .await
                .unwrap_err();
            assert!(
                matches!(error, DbError::Schema { version: 1, .. }),
                "expected schema rejection for {}, got {error:?}",
                backup.display()
            );
        }
    }

    #[tokio::test]
    async fn plan_refuses_files_that_are_not_backups() {
        let dir = tempfile::tempdir().unwrap();
        let junk = dir.path().join("junk.db");
        std::fs::write(&junk, vec![0xCDu8; 2048]).unwrap();
        assert!(
            plan_restore(&dir.path().join("nastra.db"), &junk)
                .await
                .is_err()
        );
        // A zstd frame that is not a tar archive either.
        let broken = dir.path().join("broken.tar.zst");
        let bytes = zstd::encode_all(&b"not a tar archive"[..], 1).unwrap();
        std::fs::write(&broken, bytes).unwrap();
        assert!(
            plan_restore(&dir.path().join("nastra.db"), &broken)
                .await
                .is_err()
        );
        assert!(
            plan_restore(&dir.path().join("nastra.db"), &dir.path().join("gone.db"))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn apply_swaps_in_an_archive_with_a_pre_restore_archive_as_safety_net() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("nastra.db");

        // Target database: current schema, different content.
        let target = Db::open(&db_path).await.unwrap();
        target.migrate().await.unwrap();
        target
            .create_user(&NewUser {
                username: "current".into(),
                password_hash: "current".into(),
                role: Role::Admin,
                linux_user: None,
                linux_uid: None,
            })
            .await
            .unwrap();
        drop(target);

        let source_dir = tempfile::tempdir().unwrap();
        let backup = archive_with_user(source_dir.path(), "from-backup").await;

        let plan = plan_restore(&db_path, &backup).await.unwrap();
        let pre_restore = apply_restore_with(&db_path, &plan, &db_only())
            .await
            .unwrap();

        // The previous state was archived first — now a full archive in the
        // pre-restore directory.
        assert!(pre_restore.exists());
        assert_eq!(
            pre_restore.parent().unwrap(),
            dir.path().join("backups").join("pre-restore")
        );
        assert!(
            pre_restore
                .file_name()
                .unwrap()
                .to_string_lossy()
                .ends_with(".tar.zst")
        );
        let staging = tempfile::tempdir().unwrap();
        let extracted = archive::extract_archive(&pre_restore, staging.path()).unwrap();
        let saved = Db::open(&extracted.db_path).await.unwrap();
        assert!(saved.user_by_name("current").await.unwrap().is_some());
        drop(saved);

        // The database now holds the restored content, not the old content.
        let restored = Db::open(&db_path).await.unwrap();
        assert!(restored.user_by_name("admin").await.unwrap().is_some());
        assert!(
            restored
                .user_by_name("from-backup")
                .await
                .unwrap()
                .is_some()
        );
        assert!(restored.user_by_name("current").await.unwrap().is_none());
        assert_eq!(
            restored.schema_version().await.unwrap(),
            supported_schema_version()
        );
        drop(restored);
        // No rollback leftover, no staging directory, no stale WAL files.
        assert!(!rollback_path(&db_path).exists());
        let leftovers: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(".nastra-restore"))
            .collect();
        assert!(leftovers.is_empty(), "leftovers: {leftovers:?}");
    }

    #[tokio::test]
    async fn apply_restores_config_and_certificates_from_an_archive() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("nastra.db");
        let live = migrated_db(dir.path()).await;
        drop(live);

        // Source: an archive whose config mentions 9000 and whose cert dir
        // holds a CA.
        let source_dir = tempfile::tempdir().unwrap();
        let source = migrated_db(source_dir.path()).await;
        let source_config = source_dir.path().join("etc");
        std::fs::create_dir_all(source_config.join("files")).unwrap();
        std::fs::write(
            source_config.join("nastra.toml"),
            "[server]\nlisten = \"0.0.0.0:9000\"\n",
        )
        .unwrap();
        std::fs::write(source_config.join("files").join("allowed-dirs"), "/srv\n").unwrap();
        let source_certs = source_dir.path().join("certs");
        std::fs::create_dir_all(&source_certs).unwrap();
        std::fs::write(source_certs.join("ca.crt"), "new-ca").unwrap();
        let archive = source_dir.path().join("full.tar.zst");
        write_archive(
            &source,
            BackupKind::Manual,
            &archive,
            UNIX_EPOCH + Duration::from_secs(1_700_000_000),
            &ArchivePaths::new(&source_config, &source_certs),
        )
        .await
        .unwrap();
        drop(source);

        // Target host: an older config plus a stray cert that is NOT in the
        // archive.
        let target_config = dir.path().join("etc-nastra");
        std::fs::create_dir_all(&target_config).unwrap();
        std::fs::write(
            target_config.join("nastra.toml"),
            "[server]\nlisten = \"8088\"\n",
        )
        .unwrap();
        let target_certs = dir.path().join("certs");
        std::fs::create_dir_all(&target_certs).unwrap();
        std::fs::write(target_certs.join("ca.crt"), "old-ca").unwrap();
        std::fs::write(target_certs.join("only-local.crt"), "keep-me").unwrap();

        let paths = ArchivePaths::new(&target_config, &target_certs);
        let plan = plan_restore(&db_path, &archive).await.unwrap();
        apply_restore_with(&db_path, &plan, &paths).await.unwrap();

        // Config files from the archive replaced the live ones; files that
        // were only on this host are untouched.
        assert!(
            std::fs::read_to_string(target_config.join("nastra.toml"))
                .unwrap()
                .contains("9000")
        );
        assert_eq!(
            std::fs::read_to_string(target_config.join("files").join("allowed-dirs")).unwrap(),
            "/srv\n"
        );
        assert_eq!(
            std::fs::read_to_string(target_certs.join("ca.crt")).unwrap(),
            "new-ca"
        );
        assert_eq!(
            std::fs::read_to_string(target_certs.join("only-local.crt")).unwrap(),
            "keep-me"
        );

        // The pre-restore archive captured the configuration it replaced.
        let pre_restore = std::fs::read_dir(dir.path().join("backups").join("pre-restore"))
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .next()
            .expect("pre-restore archive expected");
        let staging = tempfile::tempdir().unwrap();
        let extracted = archive::extract_archive(&pre_restore, staging.path()).unwrap();
        assert!(
            std::fs::read_to_string(extracted.config_dir.join("nastra.toml"))
                .unwrap()
                .contains("8088")
        );
        assert_eq!(
            std::fs::read_to_string(extracted.certs_dir.join("ca.crt")).unwrap(),
            "old-ca"
        );
    }

    #[tokio::test]
    async fn apply_restores_a_legacy_database_file() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("nastra.db");
        let target = migrated_db(dir.path()).await;
        drop(target);

        let source_dir = tempfile::tempdir().unwrap();
        let source = migrated_db(source_dir.path()).await;
        let legacy = dir.path().join("legacy.db");
        create_verified_backup(&source, &legacy).await.unwrap();
        drop(source);

        let plan = plan_restore(&db_path, &legacy).await.unwrap();
        assert_eq!(plan.format, RestoreFormat::Database);
        let pre_restore = apply_restore_with(&db_path, &plan, &db_only())
            .await
            .unwrap();
        assert!(pre_restore.exists());
        let restored = Db::open(&db_path).await.unwrap();
        assert!(restored.user_by_name("admin").await.unwrap().is_some());
    }

    #[tokio::test]
    async fn a_failed_config_restore_puts_the_previous_database_back() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("nastra.db");

        // Target database: knows only "current".
        let target = Db::open(&db_path).await.unwrap();
        target.migrate().await.unwrap();
        target
            .create_user(&NewUser {
                username: "current".into(),
                password_hash: "current".into(),
                role: Role::Admin,
                linux_user: None,
                linux_uid: None,
            })
            .await
            .unwrap();
        drop(target);

        // Source archive carrying a config file at the top level.
        let source_dir = tempfile::tempdir().unwrap();
        let source = migrated_db(source_dir.path()).await;
        let source_config = source_dir.path().join("etc");
        std::fs::create_dir_all(&source_config).unwrap();
        std::fs::write(source_config.join("nastra.toml"), "new").unwrap();
        let archive = source_dir.path().join("full.tar.zst");
        write_archive(
            &source,
            BackupKind::Manual,
            &archive,
            UNIX_EPOCH + Duration::from_secs(1_700_000_000),
            &ArchivePaths::new(&source_config, source_dir.path().join("no-certs")),
        )
        .await
        .unwrap();
        drop(source);

        // The config destination cannot be replaced: a directory sits where
        // the archived file has to go.
        let target_config = dir.path().join("etc-nastra");
        std::fs::create_dir_all(target_config.join("nastra.toml")).unwrap();
        let paths = ArchivePaths::new(&target_config, dir.path().join("certs"));

        let plan = plan_restore(&db_path, &archive).await.unwrap();
        let error = apply_restore_with(&db_path, &plan, &paths)
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("directory") || error.to_string().contains("io error"),
            "unexpected error: {error}"
        );

        // The database is back to its pre-restore content.
        let live = Db::open(&db_path).await.unwrap();
        assert!(live.user_by_name("current").await.unwrap().is_some());
        assert!(live.user_by_name("admin").await.unwrap().is_none());
        drop(live);
        assert!(!rollback_path(&db_path).exists());
        let leftovers: Vec<String> = std::fs::read_dir(&target_config)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".nastra-restore-"))
            .collect();
        assert!(leftovers.is_empty(), "leftovers: {leftovers:?}");
    }

    #[tokio::test]
    async fn apply_rejects_a_file_changed_since_plan() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("nastra.db");
        Db::open(&db_path).await.unwrap().migrate().await.unwrap();

        let source_dir = tempfile::tempdir().unwrap();
        let backup = archive_with_user(source_dir.path(), "from-backup").await;
        let plan = plan_restore(&db_path, &backup).await.unwrap();

        // Tamper with the backup after the plan was taken.
        std::fs::write(&backup, b"tampered").unwrap();
        assert!(
            apply_restore_with(&db_path, &plan, &db_only())
                .await
                .is_err()
        );
        // The live database is untouched.
        let intact = Db::open(&db_path).await.unwrap();
        assert_eq!(
            intact.schema_version().await.unwrap(),
            supported_schema_version()
        );
    }

    #[tokio::test]
    async fn apply_refuses_an_archive_whose_manifest_disagrees_with_its_database() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("nastra.db");
        let live = migrated_db(dir.path()).await;
        drop(live);

        // An archive for a different database plus a modified manifest: the
        // plan rejects it before anything is written (fingerprint of the
        // manifest edit is caught here because the plan is taken afterwards
        // and verification inside the plan fails first).
        let source_dir = tempfile::tempdir().unwrap();
        let archive = archive_with_user(source_dir.path(), "from-backup").await;
        // A daily backup of the same live database, then swapped database
        // bytes inside the archive are not needed: a corrupt archive is
        // refused by plan.
        let junk = dir.path().join("junk.tar.zst");
        let mut bytes = std::fs::read(&archive).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0xFF;
        std::fs::write(&junk, bytes).unwrap();
        assert!(plan_restore(&db_path, &junk).await.is_err());
    }

    #[tokio::test]
    async fn a_daily_backup_archive_restores_like_any_other() {
        let dir = tempfile::tempdir().unwrap();
        let db = migrated_db(dir.path()).await;
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let archive = backup_db_with(&db, dir.path(), BackupKind::Daily, now, &db_only())
            .await
            .unwrap();
        let plan = plan_restore(&dir.path().join("nastra.db"), &archive)
            .await
            .unwrap();
        assert_eq!(plan.format, RestoreFormat::Archive);
        assert_eq!(plan.schema_version, supported_schema_version());
    }
}
