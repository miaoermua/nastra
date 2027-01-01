//! Offline database restore (`docs/backup-plan.md` "恢复").
//!
//! Restore is the destructive counterpart of backup: `plan` pre-checks a
//! backup file (fingerprint, validity, schema version, target state) and
//! stores the plan next to the database; `apply` re-checks the fingerprint,
//! backs the current database up as `pre-restore-*`, stages the backup file
//! next to it, and swaps it in with two atomic renames. Any failure after the
//! swap puts the old database back. Only backups whose schema version matches
//! this build are accepted; nothing is migrated forward automatically. The
//! CLI additionally stops/starts nastra-web around this module, which only
//! touches files (`docs/dependencies.md`: single writer).

use super::backup::{backup_before_restore, file_fingerprint, verify_backup_file};
use super::{DbError, int_col, unix_seconds};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Plan file the CLI writes next to the database between plan and apply.
pub const RESTORE_PLAN_FILE_NAME: &str = "restore-plan.json";

/// Suffix of the old database while the swap is in flight and for rollback.
pub const ROLLBACK_SUFFIX: &str = "db.rollback";

/// Highest migration version this build supports.
pub fn supported_schema_version() -> u32 {
    super::MIGRATIONS.last().map(|m| m.version).unwrap_or(0)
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
/// a consistent database, and carries the schema version this build supports.
/// An older or newer schema is refused here — Nastra never migrates a restored
/// database forward on its own.
pub async fn plan_restore(db_path: &Path, file: &Path) -> Result<RestorePlan, DbError> {
    let meta = std::fs::metadata(file)
        .map_err(|_| DbError::InvalidPath(format!("backup file not found: {}", file.display())))?;
    verify_backup_file(file).await?;
    let version = read_schema_version(file).await?;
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
    })
}

/// Execute a planned restore onto `db_path` (nastra-web must be stopped; the
/// caller ensures the database is not in use). Backs the current database up
/// as `pre-restore-*` first, then swaps the backup file in with atomic
/// renames, health-checks the result, and puts the old database back on any
/// failure. Returns the pre-restore backup path.
pub async fn apply_restore(db_path: &Path, plan: &RestorePlan) -> Result<PathBuf, DbError> {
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
    verify_backup_file(&plan.file).await?;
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

    // Safety net: the current database is backed up before anything changes.
    let db = super::Db::open(db_path).await?;
    let pre_restore = backup_before_restore(&db, &dir, SystemTime::now()).await?;
    db.checkpoint().await?;
    drop(db);
    // No stale WAL state may survive into the swap.
    remove_sidecars(db_path);

    // Stage the backup next to the database so the swap renames stay atomic.
    let staged = dir.join(format!(
        ".nastra-restore-{}-{}.db",
        std::process::id(),
        unix_seconds(SystemTime::now())
    ));
    let rollback = rollback_path(db_path);
    if let Err(e) = stage_and_swap(db_path, &plan.file, &staged, &rollback).await {
        remove_sidecars(&staged);
        let _ = std::fs::remove_file(&staged);
        return Err(e);
    }

    // Health check the swapped-in database; on failure the old one comes back.
    if let Err(e) = health_check(db_path, plan).await {
        let _ = std::fs::remove_file(db_path);
        let _ = std::fs::rename(&rollback, db_path);
        remove_sidecars(db_path);
        return Err(e);
    }
    let _ = std::fs::remove_file(&rollback);
    Ok(pre_restore)
}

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
async fn read_schema_version(path: &Path) -> Result<u32, DbError> {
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
    use crate::db::backup::export_backup;
    use crate::db::users::{NewUser, Role};
    use crate::db::{Db, MIGRATIONS};
    use std::path::Path;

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

    #[tokio::test]
    async fn plan_accepts_a_current_schema_backup() {
        let dir = tempfile::tempdir().unwrap();
        let source = migrated_db(dir.path()).await;
        let backup = dir.path().join("backup.db");
        export_backup(&source, &backup).await.unwrap();
        drop(source);

        let target = dir.path().join("nastra.db");
        let plan = plan_restore(&target, &backup).await.unwrap();
        assert_eq!(plan.schema_version, supported_schema_version());
        assert_eq!(plan.file, backup);
        assert_eq!(plan.fingerprint.len(), 64);

        // Plan round-trips through the file the CLI reads on apply.
        save_plan(&target, &plan).unwrap();
        assert_eq!(load_plan(&target).unwrap(), plan);
    }

    #[tokio::test]
    async fn plan_refuses_an_old_schema_backup() {
        let dir = tempfile::tempdir().unwrap();
        // Simulate an install stopped at migration 1.
        let old = Db::open(dir.path().join("old.db")).await.unwrap();
        old.migrate_to(MIGRATIONS[0].version).await.unwrap();
        // Export, not a plain file copy: the copy would miss WAL state.
        let backup = dir.path().join("old-backup.db");
        export_backup(&old, &backup).await.unwrap();
        drop(old);

        let error = plan_restore(&dir.path().join("nastra.db"), &backup)
            .await
            .unwrap_err();
        assert!(
            matches!(error, DbError::Schema { version: 1, .. }),
            "expected schema rejection, got {error:?}"
        );
    }

    #[tokio::test]
    async fn plan_refuses_a_file_that_is_not_a_database() {
        let dir = tempfile::tempdir().unwrap();
        let junk = dir.path().join("junk.db");
        std::fs::write(&junk, vec![0xCDu8; 2048]).unwrap();
        assert!(
            plan_restore(&dir.path().join("nastra.db"), &junk)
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
    async fn apply_swaps_in_the_backup_with_a_pre_restore_safety_net() {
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

        // Backup to restore: same schema, one user.
        let source_dir = tempfile::tempdir().unwrap();
        let source = migrated_db(source_dir.path()).await;
        let backup = dir.path().join("restore-source.db");
        export_backup(&source, &backup).await.unwrap();
        drop(source);

        let plan = plan_restore(&db_path, &backup).await.unwrap();
        let pre_restore = apply_restore(&db_path, &plan).await.unwrap();

        // The old database was saved as a pre-restore backup first.
        assert!(pre_restore.exists());
        let saved = Db::open(&pre_restore).await.unwrap();
        assert!(saved.user_by_name("current").await.unwrap().is_some());
        drop(saved);

        // The database now holds the restored content, not the old content.
        let restored = Db::open(&db_path).await.unwrap();
        assert!(restored.user_by_name("admin").await.unwrap().is_some());
        assert!(restored.user_by_name("current").await.unwrap().is_none());
        assert_eq!(
            restored.schema_version().await.unwrap(),
            supported_schema_version()
        );
        drop(restored);
        // No rollback leftover and no stale WAL files.
        assert!(!rollback_path(&db_path).exists());
    }

    #[tokio::test]
    async fn apply_rejects_a_file_changed_since_plan() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("nastra.db");
        Db::open(&db_path).await.unwrap().migrate().await.unwrap();

        let source_dir = tempfile::tempdir().unwrap();
        let source = migrated_db(source_dir.path()).await;
        let backup = dir.path().join("restore-source.db");
        export_backup(&source, &backup).await.unwrap();
        drop(source);
        let plan = plan_restore(&db_path, &backup).await.unwrap();

        // Tamper with the backup after the plan was taken.
        std::fs::write(&backup, b"tampered").unwrap();
        assert!(apply_restore(&db_path, &plan).await.is_err());
        // The live database is untouched.
        let intact = Db::open(&db_path).await.unwrap();
        assert_eq!(
            intact.schema_version().await.unwrap(),
            supported_schema_version()
        );
    }
}
