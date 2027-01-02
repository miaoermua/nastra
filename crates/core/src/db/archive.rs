//! Full backup archives in `.tar.zst` form (`docs/features.md` "备份与恢复").
//!
//! An archive carries everything Nastra needs to come back on a fresh
//! install: the database snapshot (`VACUUM INTO`, verified like any other
//! backup), the `/etc/nastra` config tree, the certificate directory, and a
//! `manifest.json` pinning the format version, backup kind, creation time,
//! Nastra version, schema version, database SHA-256 and the entry list.
//!
//! Archive layout — every path is relative, and extraction refuses anything
//! that could escape its staging directory:
//!
//! ```text
//! nastra.db
//! config/nastra.toml     files from /etc/nastra, relative to it
//! config/agent.env
//! certs/ca.crt           files from /var/lib/nastra/certs
//! certs/ca.key
//! manifest.json
//! ```
//!
//! Archives land via a temporary file next to the destination and an atomic
//! rename, so a failed backup never replaces a good one. Config and
//! certificate sources are injectable ([`ArchivePaths`]) so tests never touch
//! the real `/etc/nastra`; a missing source directory is not an error (the
//! archive then simply holds the database alone, as in a fresh development
//! checkout).

use super::backup::{create_verified_backup, file_fingerprint, verify_backup_file};
use super::restore::read_schema_version;
use super::{BackupKind, Db, DbError, unix_seconds};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// File extension of a full backup archive.
pub const ARCHIVE_EXTENSION: &str = "tar.zst";
/// Manifest file inside the archive.
pub const MANIFEST_NAME: &str = "manifest.json";
/// Database snapshot inside the archive.
pub const DB_ENTRY_NAME: &str = "nastra.db";
/// Archive prefix of the `/etc/nastra` config tree.
pub const CONFIG_ENTRY_PREFIX: &str = "config/";
/// Archive prefix of the certificate directory.
pub const CERTS_ENTRY_PREFIX: &str = "certs/";
/// Archive format version written by this build; anything else is refused on
/// restore rather than guessed at.
pub const FORMAT_VERSION: u32 = 1;
/// Default config directory (`docs/config.md`).
pub const DEFAULT_CONFIG_DIR: &str = "/etc/nastra";
/// Environment override for the config directory (development and tests).
pub const CONFIG_DIR_ENV: &str = "NASTRA_CONFIG_DIR";
/// Default certificate directory; mirrors `nastra_web::tls` (`docs/config.md`).
pub const DEFAULT_CERTS_DIR: &str = "/var/lib/nastra/certs";
/// Environment override for the certificate directory.
pub const CERTS_DIR_ENV: &str = "NASTRA_CERTS_DIR";

/// zstd compression level for archives (3 = zstd's own default: fast and
/// still compact for SQLite snapshots and small text config files).
const ZSTD_LEVEL: i32 = 3;

/// Where the config tree and the certificate directory live on this host.
/// Both are optional: `None` means that source is not packaged, and
/// restoring an archive into `None` skips that tree.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ArchivePaths {
    pub config_dir: Option<PathBuf>,
    pub certs_dir: Option<PathBuf>,
}

impl ArchivePaths {
    /// Explicit source directories (tests).
    pub fn new(config_dir: impl Into<PathBuf>, certs_dir: impl Into<PathBuf>) -> Self {
        Self {
            config_dir: Some(config_dir.into()),
            certs_dir: Some(certs_dir.into()),
        }
    }

    /// Host defaults, honouring `NASTRA_CONFIG_DIR` / `NASTRA_CERTS_DIR`.
    pub fn from_env() -> Self {
        Self {
            config_dir: Some(
                env_dir(CONFIG_DIR_ENV).unwrap_or_else(|| PathBuf::from(DEFAULT_CONFIG_DIR)),
            ),
            certs_dir: Some(
                env_dir(CERTS_DIR_ENV).unwrap_or_else(|| PathBuf::from(DEFAULT_CERTS_DIR)),
            ),
        }
    }

    /// Database-only archive: no config tree, no certificates.
    pub fn none() -> Self {
        Self::default()
    }
}

fn env_dir(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
}

/// `manifest.json` of an archive: what is inside it and which build wrote it.
/// Nothing secret beyond the files themselves is recorded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveManifest {
    /// Manifest format version; see [`FORMAT_VERSION`].
    pub format_version: u32,
    /// Backup kind that produced the archive (`daily`, `manual`,
    /// `pre-migration`, `pre-restore`).
    pub kind: String,
    /// Creation time, unix seconds.
    pub created_at: u64,
    /// Nastra version that wrote the archive.
    pub nastra_version: String,
    /// Schema version of the database snapshot inside the archive.
    pub schema_version: u32,
    /// SHA-256 of `nastra.db`, hex encoded.
    pub db_sha256: String,
    /// Entries in the archive, in write order.
    pub entries: Vec<String>,
}

/// Result of unpacking an archive into a staging directory.
#[derive(Debug, Clone)]
pub struct ExtractedArchive {
    pub manifest: ArchiveManifest,
    /// Database snapshot inside the staging directory.
    pub db_path: PathBuf,
    /// Staged config tree (`<staging>/config`).
    pub config_dir: PathBuf,
    /// Staged certificate directory (`<staging>/certs`).
    pub certs_dir: PathBuf,
    /// Config files present in the archive, relative to the config dir.
    pub config_files: Vec<String>,
    /// Certificate files present in the archive, relative to the certs dir.
    pub cert_files: Vec<String>,
}

/// Source file packaged into an archive: archive entry name plus where it
/// lives on disk.
struct EntrySource {
    entry: String,
    path: PathBuf,
    mode: u32,
    mtime: u64,
}

/// Write a full archive of the database, the config tree and the certificate
/// directory to `dest`. The archive is written to a temporary file next to
/// `dest` and renamed into place, so a failure leaves `dest` untouched.
pub async fn write_archive(
    db: &Db,
    kind: BackupKind,
    dest: &Path,
    now: SystemTime,
    paths: &ArchivePaths,
) -> Result<ArchiveManifest, DbError> {
    let dir = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| DbError::InvalidPath(dest.display().to_string()))?;
    std::fs::create_dir_all(dir)?;
    let tag = unique_tag();

    // The database snapshot is produced exactly like a database-only backup:
    // VACUUM INTO next to the destination, reopened and integrity-checked. It
    // is an intermediate file and removed once it is inside the archive.
    let snapshot = dir.join(format!(".nastra-snapshot-{tag}.db"));
    let tmp = dir.join(format!(".nastra-archive-{tag}.tmp"));

    let result = async {
        create_verified_backup(db, &snapshot).await?;
        let schema_version = read_schema_version(&snapshot).await?;
        let db_sha256 = file_fingerprint(&snapshot)?;

        let mut sources = vec![EntrySource {
            entry: DB_ENTRY_NAME.to_string(),
            path: snapshot.clone(),
            mode: 0o600,
            mtime: unix_seconds(now),
        }];
        let config = collect_tree(paths.config_dir.as_deref(), CONFIG_ENTRY_PREFIX);
        let certs = collect_tree(paths.certs_dir.as_deref(), CERTS_ENTRY_PREFIX);
        sources.extend(config);
        sources.extend(certs);

        let manifest = ArchiveManifest {
            format_version: FORMAT_VERSION,
            kind: kind.as_str().to_string(),
            created_at: unix_seconds(now),
            nastra_version: env!("CARGO_PKG_VERSION").to_string(),
            schema_version,
            db_sha256,
            entries: sources
                .iter()
                .map(|s| s.entry.clone())
                .chain(std::iter::once(MANIFEST_NAME.to_string()))
                .collect(),
        };

        write_tar_zst(&tmp, &sources, &manifest)?;
        std::fs::rename(&tmp, dest)?;
        Ok(manifest)
    }
    .await;

    let _ = std::fs::remove_file(&tmp);
    remove_db_files(&snapshot);
    result
}

/// Files packaged from `root` (a config or certificate tree), prefixed with
/// `prefix`. Directories, symlinks and other special files are skipped —
/// only regular files carry content worth archiving. A missing or unreadable
/// directory yields no entries: the archive stays valid without it.
fn collect_tree(root: Option<&Path>, prefix: &str) -> Vec<EntrySource> {
    let Some(root) = root else {
        return Vec::new();
    };
    let mut files = Vec::new();
    walk_tree(root, root, &mut files);
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files
        .into_iter()
        .map(|(rel, path, mode, mtime)| EntrySource {
            entry: format!("{prefix}{rel}"),
            path,
            mode,
            mtime,
        })
        .collect()
}

fn walk_tree(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf, u32, u64)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            walk_tree(root, &path, out);
        } else if meta.is_file() {
            let Ok(rel) = path.strip_prefix(root) else {
                continue;
            };
            let rel = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            if rel.is_empty() {
                continue;
            }
            out.push((rel, path.clone(), mode_of(&meta), mtime_of(&meta)));
        }
    }
}

#[cfg(unix)]
fn mode_of(meta: &std::fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o777
}

#[cfg(not(unix))]
fn mode_of(_meta: &std::fs::Metadata) -> u32 {
    0o644
}

fn mtime_of(meta: &std::fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Pack the prepared entries plus the manifest into a zstd-compressed tar at
/// `dest`.
fn write_tar_zst(
    dest: &Path,
    sources: &[EntrySource],
    manifest: &ArchiveManifest,
) -> Result<(), DbError> {
    let file = File::create(dest)?;
    // The archive carries the certificate directory, private keys included:
    // keep it owner-only from the first byte written.
    restrict_to_owner(dest);
    let encoder = zstd::stream::write::Encoder::new(file, ZSTD_LEVEL)?;
    let mut tar = tar::Builder::new(encoder);
    for source in sources {
        let mut file = File::open(&source.path)?;
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Regular);
        header.set_size(std::fs::metadata(&source.path)?.len());
        header.set_mode(source.mode);
        header.set_mtime(source.mtime);
        tar.append_data(&mut header, &source.entry, &mut file)?;
    }
    let json = serde_json::to_vec_pretty(manifest)
        .map_err(|e| DbError::Restore(format!("cannot encode archive manifest: {e}")))?;
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(tar::EntryType::Regular);
    header.set_size(json.len() as u64);
    header.set_mode(0o600);
    header.set_mtime(manifest.created_at);
    tar.append_data(&mut header, MANIFEST_NAME, json.as_slice())?;
    // `into_inner` writes the tar end-of-archive blocks; `finish` closes the
    // zstd frame.
    let encoder = tar.into_inner()?;
    let file = encoder.finish()?;
    file.sync_all()?;
    Ok(())
}

/// Unpack `archive` into `staging` (created if needed), refusing any entry
/// whose path could escape it. Only the three known roots are unpacked
/// (`nastra.db`, `config/…`, `certs/…`, plus the manifest); entries from a
/// newer format are ignored.
pub fn extract_archive(archive: &Path, staging: &Path) -> Result<ExtractedArchive, DbError> {
    std::fs::create_dir_all(staging)?;
    // The staging tree holds the database and private keys while a restore is
    // in flight: keep it owner-only.
    restrict_dir_to_owner(staging);
    let file = File::open(archive)?;
    let decoder = zstd::stream::read::Decoder::new(file)?;
    let mut tar = tar::Archive::new(decoder);

    let mut manifest: Option<ArchiveManifest> = None;
    let mut has_db = false;
    let mut config_files = Vec::new();
    let mut cert_files = Vec::new();

    for entry in tar.entries()? {
        let mut entry = entry?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let raw = entry
            .path()?
            .to_str()
            .map(str::to_string)
            .ok_or_else(|| DbError::Restore("archive entry name is not valid UTF-8".into()))?;
        let name = safe_entry_path(&raw)?;
        let mode = entry.header().mode().unwrap_or(0o644);
        if name == DB_ENTRY_NAME {
            unpack_entry(&mut entry, &staging.join(DB_ENTRY_NAME), mode)?;
            has_db = true;
        } else if name == MANIFEST_NAME {
            let mut text = String::new();
            entry.read_to_string(&mut text)?;
            manifest = Some(
                serde_json::from_str(&text)
                    .map_err(|e| DbError::Restore(format!("archive manifest is invalid: {e}")))?,
            );
        } else if let Some(inner) = name.strip_prefix(CONFIG_ENTRY_PREFIX) {
            unpack_entry(&mut entry, &staging.join("config").join(inner), mode)?;
            config_files.push(inner.to_string());
        } else if let Some(inner) = name.strip_prefix(CERTS_ENTRY_PREFIX) {
            unpack_entry(&mut entry, &staging.join("certs").join(inner), mode)?;
            cert_files.push(inner.to_string());
        }
    }

    let manifest =
        manifest.ok_or_else(|| DbError::Restore("archive has no manifest.json".into()))?;
    if !has_db {
        return Err(DbError::Restore(
            "archive does not contain nastra.db".into(),
        ));
    }
    Ok(ExtractedArchive {
        manifest,
        db_path: staging.join(DB_ENTRY_NAME),
        config_dir: staging.join("config"),
        certs_dir: staging.join("certs"),
        config_files,
        cert_files,
    })
}

/// Validate an archive entry path and return it normalised with `/`
/// separators. Absolute paths, `..` components, drive prefixes and
/// backslashes are rejected outright: a restore must never write outside the
/// directories it is meant to restore.
fn safe_entry_path(raw: &str) -> Result<String, DbError> {
    let unsafe_path = || DbError::Restore(format!("unsafe archive entry path: {raw}"));
    if raw.is_empty() || raw.contains('\\') || raw.contains('\0') {
        return Err(unsafe_path());
    }
    let path = Path::new(raw);
    if path.is_absolute() {
        return Err(unsafe_path());
    }
    let mut parts = Vec::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => {
                let part = part.to_str().ok_or_else(unsafe_path)?;
                if part == "." || part == ".." {
                    return Err(unsafe_path());
                }
                parts.push(part.to_string());
            }
            Component::CurDir => {}
            _ => return Err(unsafe_path()),
        }
    }
    if parts.is_empty() {
        return Err(unsafe_path());
    }
    Ok(parts.join("/"))
}

/// Copy one archive entry to `dest`, creating parent directories and
/// restoring the recorded unix mode (private keys come back 0600).
fn unpack_entry(
    entry: &mut tar::Entry<'_, impl Read>,
    dest: &Path,
    mode: u32,
) -> Result<(), DbError> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = File::create(dest)?;
    std::io::copy(entry, &mut file)?;
    file.sync_all()?;
    drop(file);
    set_mode(dest, mode);
    Ok(())
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode & 0o777));
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) {}

/// Keep an archive owner-only: it holds the CA private key.
#[cfg(unix)]
fn restrict_to_owner(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn restrict_to_owner(_path: &Path) {}

/// Staging directories hold the database and private keys: owner-only.
#[cfg(unix)]
fn restrict_dir_to_owner(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
}

#[cfg(not(unix))]
fn restrict_dir_to_owner(_path: &Path) {}

/// Verify an extracted archive: manifest format, database hash, database
/// integrity and schema version. Fails with a clear message rather than
/// restoring something that does not match its manifest.
pub async fn verify_extracted(extracted: &ExtractedArchive) -> Result<(), DbError> {
    let manifest = &extracted.manifest;
    if manifest.format_version != FORMAT_VERSION {
        return Err(DbError::Restore(format!(
            "archive format version {} is not supported by this build (supported: {FORMAT_VERSION})",
            manifest.format_version
        )));
    }
    let actual = file_fingerprint(&extracted.db_path)?;
    if actual != manifest.db_sha256 {
        return Err(DbError::Restore(
            "archive database does not match the sha256 recorded in its manifest".into(),
        ));
    }
    verify_backup_file(&extracted.db_path).await?;
    let version = read_schema_version(&extracted.db_path).await?;
    if version != manifest.schema_version {
        return Err(DbError::Restore(format!(
            "archive manifest records schema version {} but the database reports {version}",
            manifest.schema_version
        )));
    }
    Ok(())
}

/// Extract and verify an archive in a throw-away staging directory under the
/// system temp dir, returning its manifest.
pub async fn verify_archive(archive: &Path) -> Result<ArchiveManifest, DbError> {
    let staging = fresh_temp_staging()?;
    let result = async {
        let extracted = extract_archive(archive, &staging)?;
        verify_extracted(&extracted).await?;
        Ok(extracted.manifest)
    }
    .await;
    let _ = std::fs::remove_dir_all(&staging);
    result
}

/// A staging directory in the system temp dir that did not exist a moment
/// ago: `create_dir` (not `create_dir_all`) so an existing path — possibly
/// planted — is never reused, and a collision just retries with a new name.
fn fresh_temp_staging() -> Result<PathBuf, DbError> {
    for attempt in 0..8 {
        let dir = std::env::temp_dir().join(format!("nastra-verify-{}-{attempt}", unique_tag()));
        match std::fs::create_dir(&dir) {
            Ok(()) => {
                restrict_dir_to_owner(&dir);
                return Ok(dir);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Err(DbError::Restore(
        "cannot create a staging directory in the temp dir".into(),
    ))
}

/// `<pid>-<nanos>` used to keep temporary files and staging directories
/// unique even when several backups run in the same process.
fn unique_tag() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("{}-{nanos}", std::process::id())
}

/// Remove a database file plus the WAL sidecars a verification pass may have
/// left behind.
fn remove_db_files(path: &Path) {
    let _ = std::fs::remove_file(path);
    for suffix in ["-wal", "-shm"] {
        let mut name = path.as_os_str().to_os_string();
        name.push(suffix);
        let _ = std::fs::remove_file(PathBuf::from(name));
    }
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

    /// Config tree + certificate directory fixtures.
    fn source_tree(dir: &Path) -> (PathBuf, PathBuf) {
        let config = dir.join("etc-nastra");
        std::fs::create_dir_all(config.join("files")).unwrap();
        std::fs::create_dir_all(config.join("modules.d")).unwrap();
        std::fs::write(
            config.join("nastra.toml"),
            "[server]\nlisten = \"0.0.0.0:8088\"\n",
        )
        .unwrap();
        std::fs::write(config.join("agent.env"), "NASTRA_MOUNT_ROOT=/mnt\n").unwrap();
        std::fs::write(config.join("files").join("allowed-dirs"), "/srv\n").unwrap();
        std::fs::write(
            config.join("modules.d").join("hello.toml"),
            "enabled = true\n",
        )
        .unwrap();
        let certs = dir.join("certs");
        std::fs::create_dir_all(&certs).unwrap();
        std::fs::write(certs.join("ca.crt"), b"-----BEGIN CERTIFICATE-----\n").unwrap();
        std::fs::write(certs.join("ca.key"), b"private").unwrap();
        (config, certs)
    }

    #[tokio::test]
    async fn archive_roundtrip_restores_database_config_and_certs() {
        let dir = tempfile::tempdir().unwrap();
        let db = seeded_db(dir.path()).await;
        let (config, certs) = source_tree(dir.path());
        let paths = ArchivePaths::new(&config, &certs);
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let archive = dir.path().join("nastra-manual-1700000000.tar.zst");

        let manifest = write_archive(&db, BackupKind::Manual, &archive, now, &paths)
            .await
            .unwrap();
        assert!(archive.exists());
        assert_eq!(manifest.format_version, FORMAT_VERSION);
        assert_eq!(manifest.kind, "manual");
        assert_eq!(manifest.created_at, 1_700_000_000);
        assert_eq!(
            manifest.schema_version,
            super::super::restore::supported_schema_version()
        );
        assert_eq!(manifest.db_sha256.len(), 64);
        assert!(manifest.entries.contains(&"nastra.db".to_string()));
        assert!(manifest.entries.contains(&"config/nastra.toml".to_string()));
        assert!(
            manifest
                .entries
                .contains(&"config/files/allowed-dirs".to_string())
        );
        assert!(manifest.entries.contains(&"certs/ca.key".to_string()));
        assert!(manifest.entries.contains(&"manifest.json".to_string()));

        let staging = tempfile::tempdir().unwrap();
        let extracted = extract_archive(&archive, staging.path()).unwrap();
        verify_extracted(&extracted).await.unwrap();
        assert_eq!(extracted.manifest, manifest);

        // The database inside opens with the data written before the backup.
        let reopened = Db::open(&extracted.db_path).await.unwrap();
        assert!(reopened.user_by_name("admin").await.unwrap().is_some());
        drop(reopened);

        // Config and certificate files came back with their content.
        let mut config_files = extracted.config_files.clone();
        config_files.sort();
        assert_eq!(
            config_files,
            vec![
                "agent.env",
                "files/allowed-dirs",
                "modules.d/hello.toml",
                "nastra.toml"
            ]
        );
        assert!(
            std::fs::read_to_string(extracted.config_dir.join("nastra.toml"))
                .unwrap()
                .contains("8088")
        );
        assert_eq!(
            std::fs::read_to_string(extracted.certs_dir.join("ca.crt")).unwrap(),
            "-----BEGIN CERTIFICATE-----\n"
        );

        // The temporary database snapshot next to the archive is gone.
        let leftovers: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with('.'))
            .collect();
        assert!(
            leftovers.is_empty(),
            "temporary files left behind: {leftovers:?}"
        );
    }

    #[tokio::test]
    async fn missing_config_and_certs_directories_are_not_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let db = seeded_db(dir.path()).await;
        let paths = ArchivePaths::new(
            dir.path().join("no-such-config"),
            dir.path().join("no-certs"),
        );
        let archive = dir.path().join("db-only.tar.zst");
        let manifest = write_archive(
            &db,
            BackupKind::Daily,
            &archive,
            UNIX_EPOCH + Duration::from_secs(1_700_000_000),
            &paths,
        )
        .await
        .unwrap();
        assert_eq!(
            manifest.entries,
            vec!["nastra.db".to_string(), "manifest.json".to_string()]
        );
        let staging = tempfile::tempdir().unwrap();
        let extracted = extract_archive(&archive, staging.path()).unwrap();
        verify_extracted(&extracted).await.unwrap();
        assert!(extracted.config_files.is_empty());
        assert!(extracted.cert_files.is_empty());
    }

    #[tokio::test]
    async fn archive_keeps_private_key_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let db = seeded_db(dir.path()).await;
        let (config, certs) = source_tree(dir.path());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(certs.join("ca.key"), std::fs::Permissions::from_mode(0o600))
                .unwrap();
        }
        let paths = ArchivePaths::new(&config, &certs);
        let archive = dir.path().join("perms.tar.zst");
        write_archive(&db, BackupKind::Manual, &archive, SystemTime::now(), &paths)
            .await
            .unwrap();
        let staging = tempfile::tempdir().unwrap();
        let extracted = extract_archive(&archive, staging.path()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(extracted.certs_dir.join("ca.key"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
            // The archive itself holds that key, so it is owner-only too.
            let archive_mode = std::fs::metadata(&archive).unwrap().permissions().mode() & 0o777;
            assert_eq!(archive_mode, 0o600);
        }
        assert!(extracted.certs_dir.join("ca.crt").exists());
    }

    #[tokio::test]
    async fn tampered_database_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let db = seeded_db(dir.path()).await;
        let archive = dir.path().join("tampered.tar.zst");
        write_archive(
            &db,
            BackupKind::Manual,
            &archive,
            SystemTime::now(),
            &ArchivePaths::none(),
        )
        .await
        .unwrap();

        // Swap the database for another valid database: the hash in the
        // manifest no longer matches, so verification refuses it.
        let other_dir = tempfile::tempdir().unwrap();
        let other = seeded_db(other_dir.path()).await;
        other
            .create_user(&NewUser {
                username: "someone-else".into(),
                password_hash: "hash".into(),
                role: Role::User,
                linux_user: None,
                linux_uid: None,
            })
            .await
            .unwrap();
        let other_archive = dir.path().join("other.tar.zst");
        write_archive(
            &other,
            BackupKind::Manual,
            &other_archive,
            SystemTime::now(),
            &ArchivePaths::none(),
        )
        .await
        .unwrap();
        let staging = tempfile::tempdir().unwrap();
        let extracted = extract_archive(&archive, staging.path()).unwrap();
        std::fs::copy(
            extract_archive(&other_archive, &staging.path().join("other"))
                .unwrap()
                .db_path,
            &extracted.db_path,
        )
        .unwrap();
        let error = verify_extracted(&extracted).await.unwrap_err();
        assert!(
            error.to_string().contains("does not match the sha256"),
            "unexpected error: {error}"
        );
    }

    #[tokio::test]
    async fn manifest_format_version_is_enforced() {
        let dir = tempfile::tempdir().unwrap();
        let db = seeded_db(dir.path()).await;
        let archive = dir.path().join("future.tar.zst");
        write_archive(
            &db,
            BackupKind::Manual,
            &archive,
            SystemTime::now(),
            &ArchivePaths::none(),
        )
        .await
        .unwrap();
        let staging = tempfile::tempdir().unwrap();
        let mut extracted = extract_archive(&archive, staging.path()).unwrap();
        extracted.manifest.format_version = FORMAT_VERSION + 1;
        let error = verify_extracted(&extracted).await.unwrap_err();
        assert!(error.to_string().contains("format version"));
    }

    /// A manifest that parses, for archives forged entry by entry.
    const FORGED_MANIFEST: &[u8] = br#"{"format_version":1,"kind":"manual","created_at":0,"nastra_version":"0.0.0","schema_version":0,"db_sha256":"","entries":[]}"#;

    /// Build an archive whose entries are exactly `entries`, bypassing the
    /// writer: `append_data` refuses `..` paths, and the extractor has to
    /// cope with archives written by anything.
    fn forged_archive(path: &Path, entries: &[(&str, &[u8])]) {
        let file = File::create(path).unwrap();
        let encoder = zstd::stream::write::Encoder::new(file, 1).unwrap();
        let mut tar = tar::Builder::new(encoder);
        for (name, body) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Regular);
            header.set_size(body.len() as u64);
            header.set_mode(0o644);
            // The name goes straight into the on-disk field: `set_path` would
            // normalise or reject the hostile paths these tests need.
            let bytes = name.as_bytes();
            header.as_old_mut().name[..bytes.len()].copy_from_slice(bytes);
            header.set_cksum();
            tar.append(&header, *body).unwrap();
        }
        let encoder = tar.into_inner().unwrap();
        encoder.finish().unwrap();
    }

    #[test]
    fn extraction_rejects_traversal_and_absolute_paths() {
        let dir = tempfile::tempdir().unwrap();
        for (name, raw) in [
            ("dotdot", "../escape.txt"),
            ("nested-dotdot", "config/../../escape.txt"),
            ("absolute", "/etc/passwd"),
            ("backslash", "config\\..\\escape.txt"),
            ("dotdot-only", ".."),
        ] {
            let archive = dir.path().join(format!("{name}.tar.zst"));
            forged_archive(
                &archive,
                &[("manifest.json", FORGED_MANIFEST), (raw, b"nope")],
            );
            let staging = dir.path().join(format!("staging-{name}"));
            let error = extract_archive(&archive, &staging).unwrap_err();
            assert!(
                error.to_string().contains("unsafe archive entry path"),
                "{name}: unexpected error {error}"
            );
            assert!(!dir.path().join("escape.txt").exists());
            assert!(!staging.join("escape.txt").exists());
        }
        // Sanity check: the forged writer itself produces readable archives
        // for a safe name, so the rejections above are about the path only.
        let ok = dir.path().join("ok.tar.zst");
        forged_archive(
            &ok,
            &[
                ("manifest.json", FORGED_MANIFEST),
                ("config/nastra.toml", b"x"),
            ],
        );
        let staging = dir.path().join("staging-ok");
        // No nastra.db in the forged archive, which is reported as such.
        let error = extract_archive(&ok, &staging).unwrap_err();
        assert!(
            error.to_string().contains("does not contain nastra.db"),
            "{error}"
        );
    }

    #[test]
    fn archive_without_manifest_or_database_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let no_manifest = dir.path().join("no-manifest.tar.zst");
        forged_archive(&no_manifest, &[("nastra.db", b"x")]);
        let error = extract_archive(&no_manifest, &dir.path().join("s1")).unwrap_err();
        assert!(error.to_string().contains("no manifest.json"), "{error}");

        let no_db = dir.path().join("no-db.tar.zst");
        forged_archive(&no_db, &[("manifest.json", FORGED_MANIFEST)]);
        let error = extract_archive(&no_db, &dir.path().join("s2")).unwrap_err();
        assert!(
            error.to_string().contains("does not contain nastra.db"),
            "{error}"
        );

        let bad_manifest = dir.path().join("bad-manifest.tar.zst");
        forged_archive(&bad_manifest, &[("manifest.json", b"{}")]);
        let error = extract_archive(&bad_manifest, &dir.path().join("s3")).unwrap_err();
        assert!(error.to_string().contains("manifest is invalid"), "{error}");
    }

    #[test]
    fn safe_entry_path_normalises_and_accepts_safe_names() {
        assert_eq!(safe_entry_path("nastra.db").unwrap(), "nastra.db");
        assert_eq!(
            safe_entry_path("config/files/allowed-dirs").unwrap(),
            "config/files/allowed-dirs"
        );
        assert_eq!(safe_entry_path("./config/a").unwrap(), "config/a");
        assert!(safe_entry_path("").is_err());
        assert!(safe_entry_path("/nastra.db").is_err());
        assert!(safe_entry_path("config/../x").is_err());
    }
}
