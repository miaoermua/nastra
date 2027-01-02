//! Data access layer backed by Turso (`docs/dependencies.md`).
//!
//! All SQL in Nastra lives in this module tree; the rest of the workspace only
//! calls the repository methods on [`Db`] and exchanges the plain data types
//! re-exported here. Only `nastra-web` opens the database in normal operation;
//! `nastra admin` may open it only while `nastra-web` is stopped.

pub mod archive;
pub mod backup;
pub mod jobs;
pub mod migrations;
pub mod notifications;
pub mod passkeys;
pub mod restore;
pub mod roles;
pub mod sessions;
pub mod settings;
pub mod sync;
pub mod tokens;
pub mod users;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::{Mutex, MutexGuard};

pub use archive::{
    ARCHIVE_EXTENSION, ArchiveManifest, ArchivePaths, CERTS_DIR_ENV, CONFIG_DIR_ENV,
    DEFAULT_CERTS_DIR, DEFAULT_CONFIG_DIR, extract_archive, verify_archive, verify_extracted,
    write_archive,
};
pub use backup::{
    BackupFile, BackupKind, BackupSettings, backup_before_migration, backup_before_migration_with,
    backup_before_restore, backup_before_restore_with, backup_db, backup_db_with, daily_backup,
    daily_backup_due, daily_backup_exists_for, daily_backup_with, due_at, export_backup,
    export_backup_with, file_fingerprint, find_backup, list_backups, parse_backup_time,
    verify_backup_file,
};
pub use jobs::JobRecord;
pub use migrations::{MIGRATIONS, Migration};
pub use notifications::NotificationRecord;
pub use passkeys::PasskeyRecord;
pub use sessions::SessionRecord;
pub use sync::{SyncRule, SyncRuleInput};
pub use tokens::DeviceTokenRecord;
pub use users::{NewUser, Role, StoredUser};

/// Default database location from `docs/config.md` (`data.dir = /var/lib/nastra`).
pub const DEFAULT_DB_PATH: &str = "/var/lib/nastra/nastra.db";

/// Errors returned by the data access layer.
#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("database error: {0}")]
    Turso(#[from] turso::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid database path: {0}")]
    InvalidPath(String),
    #[error("user already exists: {0}")]
    UserExists(String),
    #[error("migration {version} ({name}) failed: {detail}")]
    Migration {
        version: u32,
        name: &'static str,
        detail: String,
    },
    #[error("unsupported schema version {version}: {detail}")]
    Schema { version: u32, detail: String },
    #[error("restore failed: {0}")]
    Restore(String),
    #[error("invalid value: {0}")]
    Invalid(String),
}

/// Outcome of opening and migrating a database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationOutcome {
    /// Migration versions applied by this call.
    pub applied: Vec<u32>,
    /// Backup taken before migrating an existing database, if any.
    pub backup: Option<PathBuf>,
}

/// Shared handle to the Nastra database. Cheap to clone.
#[derive(Clone)]
pub struct Db {
    inner: Arc<DbInner>,
}

struct DbInner {
    // Keep the Database alive alongside its connection.
    _database: turso::Database,
    conn: Mutex<turso::Connection>,
    path: PathBuf,
}

impl Db {
    /// Open (creating if needed) the database file at `path`.
    ///
    /// The caller is responsible for running [`Db::migrate`]; use
    /// [`open_and_migrate`] to do both with a pre-migration backup.
    pub async fn open(path: impl AsRef<Path>) -> Result<Self, DbError> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let path_str = path
            .to_str()
            .ok_or_else(|| DbError::InvalidPath(path.display().to_string()))?
            .to_string();
        let database = turso::Builder::new_local(&path_str)
            .build()
            .await
            .map_err(DbError::Turso)?;
        let conn = database.connect().map_err(DbError::Turso)?;
        Ok(Self {
            inner: Arc::new(DbInner {
                _database: database,
                conn: Mutex::new(conn),
                path,
            }),
        })
    }

    /// Filesystem path of the database file.
    pub fn path(&self) -> &Path {
        &self.inner.path
    }

    pub(crate) async fn conn(&self) -> MutexGuard<'_, turso::Connection> {
        self.inner.conn.lock().await
    }

    /// Ensure the migration bookkeeping table exists.
    async fn ensure_version_table(&self) -> Result<(), DbError> {
        let conn = self.conn().await;
        conn.execute(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                version INTEGER PRIMARY KEY,
                name TEXT NOT NULL,
                applied_at INTEGER NOT NULL
            )",
            (),
        )
        .await?;
        Ok(())
    }

    /// Highest applied migration version, or 0 for an empty database.
    pub async fn schema_version(&self) -> Result<u32, DbError> {
        self.ensure_version_table().await?;
        let conn = self.conn().await;
        let mut rows = conn
            .query(
                "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
                (),
            )
            .await?;
        let row = rows.next().await?;
        match row {
            Some(row) => Ok(int_col(&row, 0)? as u32),
            None => Ok(0),
        }
    }

    /// Migrations defined in this build that are not applied yet.
    pub async fn pending_migrations(&self) -> Result<Vec<&'static Migration>, DbError> {
        let current = self.schema_version().await?;
        Ok(MIGRATIONS.iter().filter(|m| m.version > current).collect())
    }

    /// Apply every pending migration in order and return the applied versions.
    pub async fn migrate(&self) -> Result<Vec<u32>, DbError> {
        self.migrate_to(u32::MAX).await
    }

    /// Apply pending migrations up to and including `target` (used by tests to
    /// simulate an older database).
    pub async fn migrate_to(&self, target: u32) -> Result<Vec<u32>, DbError> {
        self.ensure_version_table().await?;
        let mut applied = Vec::new();
        loop {
            let current = self.schema_version().await?;
            let Some(migration) = MIGRATIONS
                .iter()
                .filter(|m| m.version > current && m.version <= target)
                .min_by_key(|m| m.version)
            else {
                break;
            };
            self.apply_migration(migration).await?;
            applied.push(migration.version);
        }
        // The RBAC seed (builtin roles + legacy role mapping) is idempotent
        // and runs whenever the database reaches the latest schema, so fresh
        // and upgraded installs converge. Partial migrations (tests
        // simulating an older install) stop before the RBAC tables exist.
        if self.schema_version().await? >= MIGRATIONS[MIGRATIONS.len() - 1].version {
            self.seed_builtin_roles().await?;
        }
        Ok(applied)
    }

    async fn apply_migration(&self, migration: &'static Migration) -> Result<(), DbError> {
        let now = unix_seconds(SystemTime::now());
        let script = format!(
            "BEGIN IMMEDIATE;\n{}\nINSERT INTO schema_migrations (version, name, applied_at) VALUES ({}, '{}', {});\nCOMMIT;",
            migration.sql, migration.version, migration.name, now
        );
        let conn = self.conn().await;
        if let Err(e) = conn.execute_batch(&script).await {
            let _ = conn.execute_batch("ROLLBACK;").await;
            return Err(DbError::Migration {
                version: migration.version,
                name: migration.name,
                detail: e.to_string(),
            });
        }
        Ok(())
    }

    /// Flush the write-ahead log into the main database file so a plain file
    /// copy is a valid backup.
    pub async fn checkpoint(&self) -> Result<(), DbError> {
        let conn = self.conn().await;
        let mut rows = conn.query("PRAGMA wal_checkpoint(TRUNCATE)", ()).await?;
        while rows.next().await?.is_some() {}
        Ok(())
    }
}

/// Open the database, apply pending migrations, and back up the existing file
/// first when it already contains schema (`docs/dependencies.md`).
pub async fn open_and_migrate(
    path: impl AsRef<Path>,
    data_dir: &Path,
    now: SystemTime,
) -> Result<(Db, MigrationOutcome), DbError> {
    let path = path.as_ref();
    let existed = path.exists();
    let db = Db::open(path).await?;
    let pending = db.pending_migrations().await?;
    let current = db.schema_version().await?;
    let mut backup = None;
    if !pending.is_empty() && existed && current > 0 {
        backup = Some(backup::backup_before_migration(&db, data_dir, now).await?);
    }
    let applied = db.migrate().await?;
    Ok((db, MigrationOutcome { applied, backup }))
}

pub fn unix_seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

// --- row helpers -----------------------------------------------------------

pub(crate) fn text_col(row: &turso::Row, idx: usize) -> Result<String, DbError> {
    match row.get_value(idx)? {
        turso::Value::Text(s) => Ok(s),
        other => Err(DbError::Schema {
            version: 0,
            detail: format!("column {idx} is not text: {other:?}"),
        }),
    }
}

pub(crate) fn opt_text_col(row: &turso::Row, idx: usize) -> Result<Option<String>, DbError> {
    match row.get_value(idx)? {
        turso::Value::Text(s) => Ok(Some(s)),
        turso::Value::Null => Ok(None),
        other => Err(DbError::Schema {
            version: 0,
            detail: format!("column {idx} is not text: {other:?}"),
        }),
    }
}

pub(crate) fn int_col(row: &turso::Row, idx: usize) -> Result<i64, DbError> {
    match row.get_value(idx)? {
        turso::Value::Integer(v) => Ok(v),
        other => Err(DbError::Schema {
            version: 0,
            detail: format!("column {idx} is not integer: {other:?}"),
        }),
    }
}

pub(crate) fn opt_int_col(row: &turso::Row, idx: usize) -> Result<Option<i64>, DbError> {
    match row.get_value(idx)? {
        turso::Value::Integer(v) => Ok(Some(v)),
        turso::Value::Null => Ok(None),
        other => Err(DbError::Schema {
            version: 0,
            detail: format!("column {idx} is not integer: {other:?}"),
        }),
    }
}

#[cfg(test)]
pub(crate) mod test_util {
    use super::{Db, DbError};
    use std::path::Path;

    /// Open a fresh database under `dir` and apply every migration.
    pub(crate) async fn migrated_db(dir: &Path) -> Db {
        let db = Db::open(dir.join("nastra.db")).await.unwrap();
        db.migrate().await.unwrap();
        db
    }

    #[allow(dead_code)]
    pub(crate) fn expect_ok<T>(result: Result<T, DbError>) -> T {
        result.expect("database operation failed")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn open_and_migrate_applies_all_migrations_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nastra.db");
        let now = SystemTime::now();

        let (db, outcome) = open_and_migrate(&path, dir.path(), now).await.unwrap();
        assert_eq!(
            outcome.applied,
            MIGRATIONS.iter().map(|m| m.version).collect::<Vec<_>>()
        );
        assert!(
            outcome.backup.is_none(),
            "fresh database needs no pre-migration backup"
        );
        assert_eq!(
            db.schema_version().await.unwrap(),
            MIGRATIONS.last().unwrap().version
        );
        assert!(db.pending_migrations().await.unwrap().is_empty());
        drop(db);

        // Reopening does not re-apply anything.
        let (db, outcome) = open_and_migrate(&path, dir.path(), now).await.unwrap();
        assert!(outcome.applied.is_empty());
        assert_eq!(
            db.schema_version().await.unwrap(),
            MIGRATIONS.last().unwrap().version
        );
    }

    #[tokio::test]
    async fn migrating_an_existing_old_database_takes_a_backup_first() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nastra.db");
        let now = SystemTime::now();

        // Simulate an older install stopped at migration 1 with data in it.
        let db = Db::open(&path).await.unwrap();
        assert_eq!(
            db.migrate_to(MIGRATIONS[0].version).await.unwrap(),
            vec![MIGRATIONS[0].version]
        );
        db.create_user(&users::NewUser {
            username: "admin".into(),
            password_hash: "hash".into(),
            role: Role::Admin,
            linux_user: None,
            linux_uid: None,
        })
        .await
        .unwrap();
        drop(db);

        let (db, outcome) = open_and_migrate(&path, dir.path(), now).await.unwrap();
        assert_eq!(
            outcome.applied,
            MIGRATIONS[1..]
                .iter()
                .map(|m| m.version)
                .collect::<Vec<_>>()
        );
        let backup = outcome.backup.expect("pre-migration backup expected");
        assert!(backup.starts_with(dir.path().join("backups")));
        assert!(backup.exists());
        assert!(
            backup
                .file_name()
                .unwrap()
                .to_string_lossy()
                .ends_with(".tar.zst")
        );

        // The archive holds a database that still has the old data.
        let staging = tempfile::tempdir().unwrap();
        let extracted = archive::extract_archive(&backup, staging.path()).unwrap();
        assert_eq!(extracted.manifest.kind, "pre-migration");
        let backup_db = Db::open(&extracted.db_path).await.unwrap();
        assert_eq!(
            backup_db.schema_version().await.unwrap(),
            MIGRATIONS[0].version
        );
        assert!(backup_db.user_by_name("admin").await.unwrap().is_some());
        drop(backup_db);

        // The live database got the new migrations and kept the user.
        assert_eq!(
            db.schema_version().await.unwrap(),
            MIGRATIONS.last().unwrap().version
        );
        assert!(db.user_by_name("admin").await.unwrap().is_some());
    }
}
