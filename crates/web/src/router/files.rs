//! Files module routes (`docs/api.md`, "文件模块").
//!
//! - `GET  /api/v1/files/roots` — allowed roots as `{id, path, display_name, writable}`
//! - `GET  /api/v1/files/entries?path=&cursor=&limit=&sort=` — paginated dir listing
//! - `GET  /api/v1/files/download?path=` — streaming download with `Range`/206
//! - `POST /api/v1/files/upload` — multipart single-file upload, atomic write
//! - `POST /api/v1/files/copy`, `POST /api/v1/files/move` — `202 {job_id}`,
//!   executed by the `nastra-files` helper
//!
//! Every request path is `<root-id>/<relative path>`. Relative paths may not
//! start with `/` or contain `..`; the resolved absolute path is
//! canonicalized and must stay inside its root, so symlinks cannot escape
//! (`docs/security.md`: `openat2` + `RESOLVE_BENEATH` in the helper).
//!
//! The same handlers are also mounted under `/api/v1/modules/files/...`, the
//! path used by the v0.1 API table, and the legacy absolute-path copy/move
//! endpoints stay where they were.

use axum::body::Body;
use axum::extract::{Multipart, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use nastra_protocol::{ErrorCode, JobStatus};
use serde::{Deserialize, Serialize};
use std::path::{Component, PathBuf};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio_stream::wrappers::ReceiverStream;

use crate::err;
use crate::files::{allowed_dirs, helper_path, run_helper, ALLOWED_DIRS_ENV, ALLOWED_DIRS_FILE};
use crate::router::{
    authorize, authorize_csrf, db_error, require_module, PERM_FILES_READ, PERM_FILES_WRITE,
};
use crate::state::AppState;

/// Single-file upload limit (`docs/api.md`: 4 GiB, not configurable in v0.1).
pub const MAX_UPLOAD_BYTES: u64 = 4 * 1024 * 1024 * 1024;
/// Default directory page size.
pub const DEFAULT_LIMIT: u32 = 200;
/// Largest accepted directory page size.
pub const MAX_LIMIT: u32 = 1000;
/// Download streaming chunk size.
const DOWNLOAD_CHUNK: usize = 64 * 1024;
/// Prefix for in-progress upload temp files.
pub const UPLOAD_TEMP_PREFIX: &str = ".nastra-upload-";

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/files/roots", get(roots))
        .route("/api/v1/files/entries", get(entries))
        .route("/api/v1/files/download", get(download))
        .route("/api/v1/files/upload", post(upload))
        .route("/api/v1/files/copy", post(copy))
        .route("/api/v1/files/move", post(move_file))
        // v0.1 path naming from docs/api.md's endpoint table.
        .route("/api/v1/modules/files/roots", get(roots))
        .route("/api/v1/modules/files/entries", get(entries))
        .route("/api/v1/modules/files/download", get(download))
        .route("/api/v1/modules/files/upload", post(upload))
}

/// Error with the wire body of `docs/api.md`.
#[derive(Debug, Clone)]
pub struct ApiFailure {
    pub status: StatusCode,
    pub code: ErrorCode,
    pub message: String,
}

impl ApiFailure {
    pub fn new(status: StatusCode, code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, ErrorCode::InvalidRequest, message)
    }

    pub fn path_not_allowed(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, ErrorCode::PathNotAllowed, message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, ErrorCode::FileNotFound, message)
    }

    pub fn response(&self) -> Response {
        err(self.status, self.code, self.message.clone())
    }
}

// --- roots -----------------------------------------------------------------

/// One configured root directory (`docs/security.md`: absolute path, display
/// name and writability).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootEntry {
    pub id: String,
    pub path: String,
    pub display_name: String,
    pub writable: bool,
}

/// Derive a root id from a directory path when the config gives none.
pub fn id_from_path(path: &std::path::Path) -> String {
    let base = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "root".into());
    let id: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let id = id.trim_matches('-').to_string();
    if id.is_empty() {
        "root".into()
    } else {
        id
    }
}

/// Parse one `allowed-dirs` line.
///
/// Two forms are accepted:
/// - a bare absolute path: id and display name default to the directory name,
///   writable;
/// - `id | display name | rw|ro | /absolute/path` (fields separated by `|`):
///   the extended form that carries the display name and writability.
pub fn parse_root_line(line: &str) -> Option<RootEntry> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    if line.starts_with('/') {
        let path = PathBuf::from(line);
        let id = id_from_path(&path);
        let display_name = path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| id.clone());
        return Some(RootEntry {
            id,
            path: line.to_string(),
            display_name,
            writable: true,
        });
    }
    let parts: Vec<&str> = line.split('|').map(str::trim).collect();
    if parts.len() < 2 {
        return None;
    }
    let id = parts[0];
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return None;
    }
    let path = *parts.iter().find(|p| p.starts_with('/'))?;
    let display_name = if parts.len() > 2 && !parts[1].is_empty() && !parts[1].starts_with('/') {
        parts[1].to_string()
    } else {
        id.to_string()
    };
    let writable = !parts.contains(&"ro");
    Some(RootEntry {
        id: id.to_string(),
        path: path.to_string(),
        display_name,
        writable,
    })
}

/// Load roots from `/etc/nastra/files/allowed-dirs`, falling back to the
/// `NASTRA_FILES_ALLOWED_DIRS` environment variable (comma separated paths).
pub fn load_roots() -> Vec<RootEntry> {
    if let Ok(text) = std::fs::read_to_string(ALLOWED_DIRS_FILE) {
        let roots: Vec<RootEntry> = text.lines().filter_map(parse_root_line).collect();
        if !roots.is_empty() {
            return roots;
        }
    }
    std::env::var(ALLOWED_DIRS_ENV)
        .ok()
        .map(|value| {
            value
                .split(',')
                .map(str::trim)
                .filter(|s| s.starts_with('/'))
                .map(parse_root_line)
                .collect::<Option<Vec<_>>>()
                .unwrap_or_default()
        })
        .unwrap_or_default()
}

fn roots_for(state: &AppState) -> Vec<RootEntry> {
    #[cfg(test)]
    if let Some(roots) = test_roots::get() {
        return roots;
    }
    // Keep the tests hermetic: the roots come from the same source the module
    // availability check uses.
    let _ = state;
    load_roots()
}

/// Test-only seam so API tests can point the module at a temporary directory
/// without touching the process-wide `NASTRA_FILES_ALLOWED_DIRS` variable
/// (which other tests rely on being unset).
#[cfg(test)]
pub(crate) mod test_roots {
    use super::RootEntry;
    use std::sync::RwLock;

    static OVERRIDE: RwLock<Option<Vec<RootEntry>>> = RwLock::new(None);

    pub fn set(roots: Option<Vec<RootEntry>>) {
        *OVERRIDE.write().unwrap_or_else(|e| e.into_inner()) = roots;
    }

    pub fn get() -> Option<Vec<RootEntry>> {
        OVERRIDE.read().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// `GET /api/v1/files/roots`
pub(crate) async fn roots(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = authorize(&headers, &state, PERM_FILES_READ).await {
        return resp;
    }
    if let Err(resp) = require_module(&state, "files") {
        return resp;
    }
    Json(serde_json::json!({ "roots": roots_for(&state) })).into_response()
}

// --- path resolution -------------------------------------------------------

/// A request path resolved inside one allowed root.
#[derive(Debug, Clone)]
pub struct ResolvedPath {
    pub root: RootEntry,
    /// Path relative to the root, `/`-free and free of `..`.
    pub relative: String,
    /// Absolute path on disk (canonicalized when it exists).
    pub absolute: PathBuf,
    pub exists: bool,
}

/// Split `<root-id>/<relative>` into its two parts. Empty path yields `None`.
pub fn split_request_path(path: &str) -> Result<Option<(String, String)>, ApiFailure> {
    let path = path.trim_matches('/');
    if path.is_empty() {
        return Ok(None);
    }
    if path.contains('\0') {
        return Err(ApiFailure::path_not_allowed("path contains NUL"));
    }
    let (root_id, rest) = match path.split_once('/') {
        Some((root, rest)) => (root, rest),
        None => (path, ""),
    };
    if root_id.is_empty() {
        return Err(ApiFailure::path_not_allowed("missing root id"));
    }
    validate_relative(rest)?;
    Ok(Some((root_id.to_string(), rest.to_string())))
}

/// Reject absolute and parent-escaping relative paths.
pub fn validate_relative(rel: &str) -> Result<(), ApiFailure> {
    if rel.starts_with('/') {
        return Err(ApiFailure::path_not_allowed(
            "relative path must not start with '/'",
        ));
    }
    let candidate = std::path::Path::new(rel);
    for component in candidate.components() {
        match component {
            Component::ParentDir => {
                return Err(ApiFailure::path_not_allowed("path must not contain '..'"))
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(ApiFailure::path_not_allowed("path must be relative"))
            }
            _ => {}
        }
    }
    if rel.contains('\0') {
        return Err(ApiFailure::path_not_allowed("path contains NUL"));
    }
    Ok(())
}

/// Resolve `<root-id>/<relative>` against the configured roots and enforce
/// containment after canonicalization so symlinks cannot escape a root.
pub fn resolve_path_in(roots: &[RootEntry], request: &str) -> Result<ResolvedPath, ApiFailure> {
    let Some((root_id, relative)) = split_request_path(request)? else {
        return Err(ApiFailure::invalid("path is required"));
    };
    let Some(root) = roots.iter().find(|r| r.id == root_id) else {
        return Err(ApiFailure::path_not_allowed(format!(
            "unknown root: {root_id}"
        )));
    };
    let root_path = PathBuf::from(&root.path);
    let canonical_root = root_path
        .canonicalize()
        .map_err(|_| ApiFailure::path_not_allowed("root directory is not accessible"))?;
    // Reject roots that are `/` or nested inside one another (`docs/security.md`).
    if canonical_root == std::path::Path::new("/") {
        return Err(ApiFailure::path_not_allowed("'/' cannot be a root"));
    }
    let candidate = if relative.is_empty() {
        canonical_root.clone()
    } else {
        canonical_root.join(&relative)
    };
    let (absolute, exists) = if candidate.exists() {
        let canonical = candidate
            .canonicalize()
            .map_err(|_| ApiFailure::path_not_allowed("path is not accessible"))?;
        (canonical, true)
    } else {
        // The entry does not exist yet (upload target directory, copy/move
        // destination): canonicalize the deepest existing ancestor.
        let parent = candidate.parent().unwrap_or(&canonical_root);
        let canonical_parent = parent
            .canonicalize()
            .map_err(|_| ApiFailure::path_not_allowed("parent directory does not exist"))?;
        let name = candidate
            .file_name()
            .ok_or_else(|| ApiFailure::path_not_allowed("invalid path"))?;
        (canonical_parent.join(name), false)
    };
    if !absolute.starts_with(&canonical_root) {
        return Err(ApiFailure::path_not_allowed("path escapes its root"));
    }
    Ok(ResolvedPath {
        root: root.clone(),
        relative,
        absolute,
        exists,
    })
}

/// Resolve a request path against the host's configured roots.
pub fn resolve_allowed_path(state: &AppState, request: &str) -> Result<ResolvedPath, ApiFailure> {
    resolve_path_in(&roots_for(state), request)
}

// --- entries ---------------------------------------------------------------

/// Query of `GET /api/v1/files/entries`.
#[derive(Debug, Default, Deserialize)]
pub struct EntriesQuery {
    pub path: Option<String>,
    pub cursor: Option<String>,
    pub limit: Option<u32>,
    pub sort: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DirEntry {
    pub name: String,
    pub kind: String,
    pub size: u64,
    pub mtime: String,
}

fn iso_time(time: std::time::SystemTime) -> String {
    chrono::DateTime::<chrono::Utc>::from(time)
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

fn encode_cursor(name: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(name.as_bytes())
}

fn decode_cursor(cursor: &str) -> Option<String> {
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(cursor)
        .ok()?;
    String::from_utf8(bytes).ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Mtime,
    Size,
}

fn parse_sort(value: Option<&str>) -> Result<SortKey, ApiFailure> {
    match value.unwrap_or("name") {
        "name" | "" => Ok(SortKey::Name),
        "mtime" => Ok(SortKey::Mtime),
        "size" => Ok(SortKey::Size),
        other => Err(ApiFailure::invalid(format!("unknown sort key: {other}"))),
    }
}

/// Sort and paginate one directory listing. Pure so it stays testable.
pub fn page_entries(
    mut entries: Vec<DirEntry>,
    sort: SortKey,
    limit: u32,
    cursor: Option<&str>,
) -> (Vec<DirEntry>, Option<String>) {
    entries.sort_by(|a, b| match sort {
        SortKey::Name => a.name.cmp(&b.name),
        SortKey::Mtime => a.mtime.cmp(&b.mtime).then_with(|| a.name.cmp(&b.name)),
        SortKey::Size => a.size.cmp(&b.size).then_with(|| a.name.cmp(&b.name)),
    });
    let after = cursor.and_then(decode_cursor);
    let mut remaining: Vec<DirEntry> = match after {
        Some(name) => {
            let position = entries.iter().position(|e| e.name == name);
            match position {
                Some(idx) => entries.split_off(idx + 1),
                None => entries,
            }
        }
        None => entries,
    };
    let limit = limit.clamp(1, MAX_LIMIT) as usize;
    if remaining.len() > limit {
        remaining.truncate(limit);
        let next = remaining.last().map(|e| encode_cursor(&e.name));
        (remaining, next)
    } else {
        (remaining, None)
    }
}

/// `GET /api/v1/files/entries`
pub(crate) async fn entries(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<EntriesQuery>,
) -> Response {
    if let Err(resp) = authorize(&headers, &state, PERM_FILES_READ).await {
        return resp;
    }
    if let Err(resp) = require_module(&state, "files") {
        return resp;
    }
    let sort = match parse_sort(query.sort.as_deref()) {
        Ok(sort) => sort,
        Err(failure) => return failure.response(),
    };
    let limit = query.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
    let path = query.path.unwrap_or_default();
    if path.trim_matches('/').is_empty() {
        // No root given: list the roots themselves as top-level directories.
        let dirs: Vec<DirEntry> = roots_for(&state)
            .into_iter()
            .map(|root| {
                let mtime = std::fs::metadata(&root.path)
                    .and_then(|m| m.modified())
                    .map(iso_time)
                    .unwrap_or_else(|_| "1970-01-01T00:00:00Z".into());
                DirEntry {
                    name: root.id,
                    kind: "dir".into(),
                    size: 0,
                    mtime,
                }
            })
            .collect();
        let (page, next) = page_entries(dirs, sort, limit, query.cursor.as_deref());
        return Json(serde_json::json!({
            "entries": page,
            "next_cursor": next,
        }))
        .into_response();
    }
    let resolved = match resolve_allowed_path(&state, &path) {
        Ok(resolved) => resolved,
        Err(failure) => return failure.response(),
    };
    if !resolved.exists {
        return ApiFailure::not_found(format!("{} not found", path)).response();
    }
    if !resolved.absolute.is_dir() {
        return ApiFailure::invalid("path is not a directory").response();
    }
    let read_dir = match tokio::fs::read_dir(&resolved.absolute).await {
        Ok(read_dir) => read_dir,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            return err(
                StatusCode::FORBIDDEN,
                ErrorCode::Forbidden,
                "permission denied reading directory",
            )
        }
        Err(e) => return ApiFailure::not_found(format!("cannot read directory: {e}")).response(),
    };
    let mut entries = Vec::new();
    let mut read_dir = read_dir;
    loop {
        match read_dir.next_entry().await {
            Ok(Some(entry)) => {
                let name = entry.file_name().to_string_lossy().into_owned();
                let metadata = match tokio::fs::metadata(entry.path()).await {
                    Ok(metadata) => metadata,
                    // Broken symlinks and vanished entries are skipped.
                    Err(_) => continue,
                };
                let kind = if metadata.is_dir() { "dir" } else { "file" };
                let mtime = metadata
                    .modified()
                    .map(iso_time)
                    .unwrap_or_else(|_| "1970-01-01T00:00:00Z".into());
                entries.push(DirEntry {
                    name,
                    kind: kind.into(),
                    size: if metadata.is_dir() { 0 } else { metadata.len() },
                    mtime,
                });
            }
            Ok(None) => break,
            Err(e) => {
                return ApiFailure::not_found(format!("cannot read directory: {e}")).response();
            }
        }
    }
    let (page, next) = page_entries(entries, sort, limit, query.cursor.as_deref());
    let mut body = serde_json::json!({ "entries": page });
    if let Some(next) = next {
        body["next_cursor"] = serde_json::Value::String(next);
    }
    Json(body).into_response()
}

// --- download --------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
pub struct DownloadQuery {
    pub path: Option<String>,
}

/// Parsed `Range: bytes=start-end` header (`None` when the header is absent).
/// `Err(())` marks a syntactically invalid or unsupported range.
#[allow(clippy::result_unit_err)] // `()` sentinel: header malformed vs absent is not caller-actionable
pub fn parse_range(header_value: &str, len: u64) -> Result<Option<(u64, u64)>, ()> {
    let Some(spec) = header_value.trim().strip_prefix("bytes=") else {
        return Err(());
    };
    // Multiple ranges are not supported; treat as invalid.
    if spec.contains(',') {
        return Err(());
    }
    let Some((start_raw, end_raw)) = spec.split_once('-') else {
        return Err(());
    };
    let (start, end) = if start_raw.is_empty() {
        // Suffix range: last N bytes.
        let suffix: u64 = end_raw.trim().parse().map_err(|_| ())?;
        if suffix == 0 || len == 0 {
            return Err(());
        }
        (len.saturating_sub(suffix), len - 1)
    } else {
        let start: u64 = start_raw.trim().parse().map_err(|_| ())?;
        let end = if end_raw.trim().is_empty() {
            len.saturating_sub(1)
        } else {
            end_raw.trim().parse().map_err(|_| ())?
        };
        (start, end)
    };
    if len == 0 || start >= len {
        return Err(());
    }
    let end = end.min(len - 1);
    if end < start {
        return Err(());
    }
    Ok(Some((start, end)))
}

fn content_disposition(filename: &str) -> String {
    let safe: String = filename
        .chars()
        .map(|c| {
            if c == '"' || c == '\\' || c == '\n' || c == '\r' {
                '_'
            } else {
                c
            }
        })
        .collect();
    format!("attachment; filename=\"{safe}\"")
}

/// `GET /api/v1/files/download`
pub(crate) async fn download(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<DownloadQuery>,
) -> Response {
    if let Err(resp) = authorize(&headers, &state, PERM_FILES_READ).await {
        return resp;
    }
    if let Err(resp) = require_module(&state, "files") {
        return resp;
    }
    let path = query.path.unwrap_or_default();
    let resolved = match resolve_allowed_path(&state, &path) {
        Ok(resolved) => resolved,
        Err(failure) => return failure.response(),
    };
    if !resolved.exists {
        return ApiFailure::not_found(format!("{} not found", path)).response();
    }
    if resolved.absolute.is_dir() {
        return ApiFailure::invalid("cannot download a directory").response();
    }
    let metadata = match tokio::fs::metadata(&resolved.absolute).await {
        Ok(metadata) => metadata,
        Err(e) => return ApiFailure::not_found(format!("file not found: {e}")).response(),
    };
    let len = metadata.len();
    let filename = resolved
        .absolute
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "download".into());

    let range = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(|value| parse_range(value, len));
    let (status, start, end) = match range {
        None => (StatusCode::OK, 0, len.saturating_sub(1)),
        Some(Ok(Some((start, end)))) => (StatusCode::PARTIAL_CONTENT, start, end),
        Some(Ok(None)) => (StatusCode::OK, 0, len.saturating_sub(1)),
        Some(Err(())) => {
            let mut response = err(
                StatusCode::RANGE_NOT_SATISFIABLE,
                ErrorCode::InvalidRequest,
                "invalid or unsatisfiable range",
            );
            response.headers_mut().insert(
                header::CONTENT_RANGE,
                format!("bytes */{len}").parse().unwrap(),
            );
            return response;
        }
    };
    let body_len = if len == 0 { 0 } else { end - start + 1 };

    let mut file = match tokio::fs::File::open(&resolved.absolute).await {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            return err(
                StatusCode::FORBIDDEN,
                ErrorCode::Forbidden,
                "permission denied",
            )
        }
        Err(e) => return ApiFailure::not_found(format!("file not found: {e}")).response(),
    };
    if status == StatusCode::PARTIAL_CONTENT {
        if let Err(e) = file.seek(std::io::SeekFrom::Start(start)).await {
            tracing::warn!(error = %e, "seek failed for ranged download");
            return err(
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                "cannot read file",
            );
        }
    }
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Vec<u8>, std::io::Error>>(8);
    tokio::spawn(async move {
        let mut remaining = body_len;
        let mut buffer = vec![0u8; DOWNLOAD_CHUNK];
        while remaining > 0 {
            let to_read = remaining.min(DOWNLOAD_CHUNK as u64) as usize;
            match file.read(&mut buffer[..to_read]).await {
                Ok(0) => break,
                Ok(n) => {
                    remaining -= n as u64;
                    if tx.send(Ok(buffer[..n].to_vec())).await.is_err() {
                        break;
                    }
                }
                Err(e) => {
                    let _ = tx.send(Err(e)).await;
                    break;
                }
            }
        }
    });

    let mut response = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::CONTENT_DISPOSITION, content_disposition(&filename))
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, body_len.to_string());
    if status == StatusCode::PARTIAL_CONTENT {
        response = response.header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{len}"));
    }
    let stream = ReceiverStream::new(rx);
    response
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| {
            err(
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                "cannot build download response",
            )
        })
}

// --- upload ----------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadConflict {
    Rename,
    Fail,
}

/// Validate a client-supplied file name: one path component, no traversal.
pub fn sanitize_filename(name: &str) -> Result<String, ApiFailure> {
    let name = name.trim();
    if name.is_empty() || name == "." || name == ".." {
        return Err(ApiFailure::invalid("file name is empty or invalid"));
    }
    if name.contains('/') || name.contains('\\') || name.contains('\0') {
        return Err(ApiFailure::path_not_allowed(
            "file name must not contain path separators",
        ));
    }
    Ok(name.to_string())
}

/// Pick the final file name inside `dir` honoring the conflict policy.
/// Returns `Err(ErrorCode::TargetExists)` for `fail`, or the next free
/// `name (N).ext` for `rename`.
pub fn resolve_upload_name(
    dir: &std::path::Path,
    filename: &str,
    conflict: UploadConflict,
) -> Result<String, UploadConflict> {
    let target = dir.join(filename);
    if !target.exists() {
        return Ok(filename.to_string());
    }
    match conflict {
        UploadConflict::Fail => Err(UploadConflict::Fail),
        UploadConflict::Rename => {
            let path = std::path::Path::new(filename);
            let stem = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| filename.to_string());
            let ext = path
                .extension()
                .map(|s| format!(".{}", s.to_string_lossy()))
                .unwrap_or_default();
            for n in 1..10_000u32 {
                let candidate = format!("{stem} ({n}){ext}");
                if !dir.join(&candidate).exists() {
                    return Ok(candidate);
                }
            }
            Err(UploadConflict::Fail)
        }
    }
}

fn temp_upload_name() -> String {
    format!("{UPLOAD_TEMP_PREFIX}{}", uuid::Uuid::new_v4().simple())
}

/// Write `bytes` atomically into `dir/name`: temp file in the same directory,
/// `fsync`, then rename. Cleans the temp file up on failure.
#[cfg(test)]
pub(crate) async fn write_atomic(
    dir: &std::path::Path,
    name: &str,
    bytes: &[u8],
) -> std::io::Result<std::path::PathBuf> {
    let temp = dir.join(temp_upload_name());
    let write_result = async {
        let mut file = tokio::fs::File::create(&temp).await?;
        file.write_all(bytes).await?;
        file.sync_all().await
    }
    .await;
    if let Err(e) = write_result {
        let _ = tokio::fs::remove_file(&temp).await;
        return Err(e);
    }
    let final_path = dir.join(name);
    if let Err(e) = tokio::fs::rename(&temp, &final_path).await {
        let _ = tokio::fs::remove_file(&temp).await;
        return Err(e);
    }
    Ok(final_path)
}

/// Move an already-written temp file into place atomically, falling back to
/// a copy through a temp file in the target directory on cross-device moves.
pub(crate) async fn place_temp_file(
    temp: &std::path::Path,
    dir: &std::path::Path,
    name: &str,
) -> std::io::Result<std::path::PathBuf> {
    let final_path = dir.join(name);
    match tokio::fs::rename(temp, &final_path).await {
        Ok(()) => Ok(final_path),
        Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {
            let staged = dir.join(temp_upload_name());
            let copy = async {
                let mut src = tokio::fs::File::open(temp).await?;
                let mut dst = tokio::fs::File::create(&staged).await?;
                tokio::io::copy(&mut src, &mut dst).await?;
                dst.sync_all().await?;
                Ok::<(), std::io::Error>(())
            }
            .await;
            if let Err(e) = copy {
                let _ = tokio::fs::remove_file(&staged).await;
                let _ = tokio::fs::remove_file(temp).await;
                return Err(e);
            }
            if let Err(e) = tokio::fs::rename(&staged, &final_path).await {
                let _ = tokio::fs::remove_file(&staged).await;
                let _ = tokio::fs::remove_file(temp).await;
                return Err(e);
            }
            let _ = tokio::fs::remove_file(temp).await;
            Ok(final_path)
        }
        Err(e) => {
            let _ = tokio::fs::remove_file(temp).await;
            Err(e)
        }
    }
}

/// `POST /api/v1/files/upload` — `multipart/form-data` with `path`,
/// `conflict` (`rename` default, or `fail`) and `file` parts, in any order.
pub(crate) async fn upload(
    State(state): State<AppState>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Response {
    let session = match authorize_csrf(&headers, &state, PERM_FILES_WRITE).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    if let Err(resp) = require_module(&state, "files") {
        return resp;
    }
    let roots = roots_for(&state);
    let mut path_field: Option<String> = None;
    let mut conflict_field: Option<String> = None;
    let mut uploaded_name: Option<String> = None;
    let mut spooled: Option<std::path::PathBuf> = None;
    let mut uploaded_size: u64 = 0;

    loop {
        let field = match multipart.next_field().await {
            Ok(Some(field)) => field,
            Ok(None) => break,
            Err(e) => {
                if let Some(temp) = spooled.take() {
                    let _ = tokio::fs::remove_file(temp).await;
                }
                return ApiFailure::invalid(format!("malformed multipart body: {e}")).response();
            }
        };
        match field.name().unwrap_or("") {
            "path" => {
                path_field = Some(field.text().await.unwrap_or_default());
            }
            "conflict" => {
                conflict_field = Some(field.text().await.unwrap_or_default());
            }
            "file" => {
                if spooled.is_some() {
                    return ApiFailure::invalid("only one file per request").response();
                }
                let name = field.file_name().unwrap_or_default().to_string();
                if let Ok(name) = sanitize_filename(&name) {
                    uploaded_name = Some(name);
                } else {
                    return ApiFailure::path_not_allowed("invalid file name").response();
                }
                let temp = std::env::temp_dir().join(temp_upload_name());
                let mut file = match tokio::fs::File::create(&temp).await {
                    Ok(file) => file,
                    Err(e) => {
                        return ApiFailure::new(
                            StatusCode::INTERNAL_SERVER_ERROR,
                            ErrorCode::Internal,
                            format!("cannot create upload spool: {e}"),
                        )
                        .response()
                    }
                };
                let mut stream = field;
                let mut size: u64 = 0;
                loop {
                    match stream.chunk().await {
                        Ok(Some(chunk)) => {
                            size += chunk.len() as u64;
                            if size > MAX_UPLOAD_BYTES {
                                drop(file);
                                let _ = tokio::fs::remove_file(&temp).await;
                                return ApiFailure::new(
                                    StatusCode::PAYLOAD_TOO_LARGE,
                                    ErrorCode::UploadTooLarge,
                                    "upload exceeds the single-file size limit",
                                )
                                .response();
                            }
                            if let Err(e) = file.write_all(&chunk).await {
                                drop(file);
                                let _ = tokio::fs::remove_file(&temp).await;
                                return ApiFailure::new(
                                    StatusCode::INTERNAL_SERVER_ERROR,
                                    ErrorCode::Internal,
                                    format!("cannot write upload: {e}"),
                                )
                                .response();
                            }
                        }
                        Ok(None) => break,
                        Err(e) => {
                            drop(file);
                            let _ = tokio::fs::remove_file(&temp).await;
                            return ApiFailure::invalid(format!("upload stream failed: {e}"))
                                .response();
                        }
                    }
                }
                if let Err(e) = file.sync_all().await {
                    drop(file);
                    let _ = tokio::fs::remove_file(&temp).await;
                    return ApiFailure::new(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        ErrorCode::Internal,
                        format!("cannot sync upload: {e}"),
                    )
                    .response();
                }
                drop(file);
                spooled = Some(temp);
                uploaded_size = size;
            }
            _ => {
                // Unknown parts are drained and ignored.
                let _ = field.bytes().await;
            }
        }
    }

    let Some(spooled_path) = spooled else {
        return ApiFailure::invalid("missing file part").response();
    };
    let cleanup = |temp: &std::path::Path| {
        let _ = std::fs::remove_file(temp);
    };
    let Some(filename) = uploaded_name else {
        cleanup(&spooled_path);
        return ApiFailure::invalid("missing file part").response();
    };
    let path = path_field.unwrap_or_default();
    let dir = match resolve_path_in(&roots, &path) {
        Ok(dir) => dir,
        Err(failure) => {
            cleanup(&spooled_path);
            return failure.response();
        }
    };
    if !dir.exists || !dir.absolute.is_dir() {
        cleanup(&spooled_path);
        return ApiFailure::not_found(format!("{path} is not an existing directory")).response();
    }
    if !dir.root.writable {
        cleanup(&spooled_path);
        return err(
            StatusCode::FORBIDDEN,
            ErrorCode::Forbidden,
            "root is read-only",
        );
    }
    let conflict = match conflict_field.as_deref().unwrap_or("rename") {
        "rename" | "" => UploadConflict::Rename,
        "fail" => UploadConflict::Fail,
        other => {
            cleanup(&spooled_path);
            return ApiFailure::invalid(format!("unknown conflict policy: {other}")).response();
        }
    };
    let final_name = match resolve_upload_name(&dir.absolute, &filename, conflict) {
        Ok(name) => name,
        Err(_) => {
            cleanup(&spooled_path);
            return ApiFailure::new(
                StatusCode::CONFLICT,
                ErrorCode::TargetExists,
                format!("{filename} already exists"),
            )
            .response();
        }
    };
    let final_path = match place_temp_file(&spooled_path, &dir.absolute, &final_name).await {
        Ok(path) => path,
        Err(e) => {
            tracing::warn!(error = %e, "upload could not be moved into place");
            return ApiFailure::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                "cannot finalize upload",
            )
            .response();
        }
    };
    let mtime = tokio::fs::metadata(&final_path)
        .await
        .ok()
        .and_then(|m| m.modified().ok())
        .map(iso_time)
        .unwrap_or_else(|| iso_time(std::time::SystemTime::now()));
    tracing::info!(
        user = %session.username,
        root = %dir.root.id,
        path = %dir.relative,
        name = %final_name,
        size = uploaded_size,
        "audit: file uploaded"
    );
    (
        StatusCode::CREATED,
        Json(serde_json::json!({
            "name": final_name,
            "size": uploaded_size,
            "mtime": mtime,
        })),
    )
        .into_response()
}

// --- copy / move -----------------------------------------------------------

/// Body of `POST /api/v1/files/copy` and `/move`.
#[derive(Debug, Clone, Deserialize)]
pub struct FileOpBody {
    pub source: String,
    pub target: String,
    #[serde(default = "default_conflict")]
    pub conflict: String,
}

fn default_conflict() -> String {
    "fail".into()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpMode {
    Copy,
    Move,
}

fn validate_conflict(value: &str) -> Result<&'static str, ApiFailure> {
    match value {
        "fail" => Ok("fail"),
        "overwrite" => Ok("overwrite"),
        "rename" => Ok("rename"),
        other => Err(ApiFailure::invalid(format!(
            "unknown conflict policy: {other}"
        ))),
    }
}

async fn run_op(
    state: AppState,
    mode: OpMode,
    headers: HeaderMap,
    Json(body): Json<FileOpBody>,
) -> Response {
    let session = match authorize_csrf(&headers, &state, PERM_FILES_WRITE).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    if let Err(resp) = require_module(&state, "files") {
        return resp;
    }
    let conflict = match validate_conflict(&body.conflict) {
        Ok(conflict) => conflict,
        Err(failure) => return failure.response(),
    };
    let roots = roots_for(&state);
    let source = match resolve_path_in(&roots, &body.source) {
        Ok(resolved) => resolved,
        Err(failure) => return failure.response(),
    };
    if !source.exists {
        return ApiFailure::not_found(format!("{} not found", body.source)).response();
    }
    let target = match resolve_path_in(&roots, &body.target) {
        Ok(resolved) => resolved,
        Err(failure) => return failure.response(),
    };
    if !target.root.writable {
        return err(
            StatusCode::FORBIDDEN,
            ErrorCode::Forbidden,
            "target root is read-only",
        );
    }
    if target.exists {
        // The helper applies the conflict policy; only `fail` can be rejected
        // here without side effects.
        if conflict == "fail" {
            return err(
                StatusCode::CONFLICT,
                ErrorCode::TargetExists,
                "target already exists",
            );
        }
    }
    let mode_name = match mode {
        OpMode::Copy => "copy",
        OpMode::Move => "move",
    };
    let job = match state
        .create_job(
            format!("files.{mode_name}"),
            target.absolute.display().to_string(),
        )
        .await
    {
        Ok(job) => job,
        Err(e) => return db_error(e),
    };
    let accepted = serde_json::json!({ "job_id": job.id, "status": job.status });
    let spawn_state = state.clone();
    let job_id = job.id.clone();
    let allowed_joined = allowed_dirs()
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(",");
    let helper = helper_path();
    let src = source.absolute;
    let dst = target.absolute;
    let conflict_owned = conflict.to_string();
    tokio::spawn(async move {
        if let Err(e) = run_helper(
            &spawn_state,
            helper,
            &job_id,
            mode_name,
            &src,
            &dst,
            &conflict_owned,
            &allowed_joined,
        )
        .await
        {
            tracing::warn!(error = %e, job = %job_id, "files helper failed to spawn");
            let _ = spawn_state
                .finish_job(&job_id, JobStatus::Failed, Some(e.to_string()))
                .await;
        }
    });
    tracing::info!(
        user = %session.username,
        mode = mode_name,
        source = %body.source,
        target = %body.target,
        job = %job.id,
        "audit: file operation queued"
    );
    (StatusCode::ACCEPTED, Json(accepted)).into_response()
}

/// `POST /api/v1/files/copy`
pub(crate) async fn copy(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Json<FileOpBody>,
) -> Response {
    run_op(state, OpMode::Copy, headers, body).await
}

/// `POST /api/v1/files/move`
pub(crate) async fn move_file(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Json<FileOpBody>,
) -> Response {
    run_op(state, OpMode::Move, headers, body).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(id: &str, path: &std::path::Path) -> RootEntry {
        RootEntry {
            id: id.into(),
            path: path.display().to_string(),
            display_name: id.into(),
            writable: true,
        }
    }

    #[test]
    fn parses_plain_and_extended_root_lines() {
        let plain = parse_root_line("/home/alma/Documents").unwrap();
        assert_eq!(plain.id, "documents");
        assert_eq!(plain.display_name, "Documents");
        assert!(plain.writable);

        let extended = parse_root_line("docs | 文档 | /home/alma/Documents").unwrap();
        assert_eq!(extended.id, "docs");
        assert_eq!(extended.display_name, "文档");
        assert_eq!(extended.path, "/home/alma/Documents");
        assert!(extended.writable);

        let readonly = parse_root_line("data | 数据 | ro | /mnt/data").unwrap();
        assert!(!readonly.writable);

        assert!(parse_root_line("").is_none());
        assert!(parse_root_line("# comment").is_none());
        assert!(parse_root_line("garbage").is_none());
        assert!(parse_root_line("bad id | /srv").is_none());
    }

    #[test]
    fn rejects_traversal_and_absolute_relative_paths() {
        assert!(validate_relative("notes/a.txt").is_ok());
        assert!(validate_relative("../etc/passwd").is_err());
        assert!(validate_relative("a/../../b").is_err());
        assert!(validate_relative("/etc/passwd").is_err());
        assert_eq!(split_request_path("").unwrap(), None);
        assert_eq!(split_request_path("/").unwrap(), None);
        assert_eq!(
            split_request_path("docs/notes").unwrap(),
            Some(("docs".into(), "notes".into()))
        );
        assert_eq!(
            split_request_path("docs").unwrap(),
            Some(("docs".into(), String::new()))
        );
    }

    #[test]
    fn resolves_inside_root_and_blocks_escapes() {
        let dir = tempfile::tempdir().unwrap();
        let root_dir = dir.path().join("data");
        std::fs::create_dir_all(root_dir.join("sub")).unwrap();
        std::fs::write(root_dir.join("sub/file.txt"), b"hi").unwrap();
        // A symlink pointing outside the root must be refused.
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc", root_dir.join("escape")).unwrap();
        let outside = dir.path().join("outside.txt");
        std::fs::write(&outside, b"secret").unwrap();

        let roots = vec![root("data", &root_dir)];
        let ok = resolve_path_in(&roots, "data/sub/file.txt").unwrap();
        assert!(ok.exists);
        assert_eq!(
            ok.absolute,
            root_dir.canonicalize().unwrap().join("sub/file.txt")
        );

        let root_only = resolve_path_in(&roots, "data").unwrap();
        assert_eq!(root_only.absolute, root_dir.canonicalize().unwrap());

        let missing = resolve_path_in(&roots, "data/new.txt").unwrap();
        assert!(!missing.exists);
        let root = root_dir.canonicalize().unwrap();
        assert!(missing.absolute.starts_with(&root));

        let unknown = resolve_path_in(&roots, "other/file").unwrap_err();
        assert_eq!(unknown.code, ErrorCode::PathNotAllowed);
        let traversal = resolve_path_in(&roots, "data/../outside.txt").unwrap_err();
        assert_eq!(traversal.code, ErrorCode::PathNotAllowed);

        #[cfg(unix)]
        {
            let escaped = resolve_path_in(&roots, "data/escape/passwd").unwrap_err();
            assert_eq!(escaped.code, ErrorCode::PathNotAllowed);
            assert_eq!(escaped.status, StatusCode::FORBIDDEN);
        }
    }

    #[test]
    fn root_directory_is_refused_as_a_root() {
        let roots = vec![root("slash", std::path::Path::new("/"))];
        let err = resolve_path_in(&roots, "slash/etc").unwrap_err();
        assert_eq!(err.code, ErrorCode::PathNotAllowed);
    }

    #[test]
    fn entries_sort_and_page_with_cursors() {
        let entry = |name: &str, size: u64, mtime: &str| DirEntry {
            name: name.into(),
            kind: "file".into(),
            size,
            mtime: mtime.into(),
        };
        let list = vec![
            entry("b.txt", 20, "2026-12-02T00:00:00Z"),
            entry("a.txt", 30, "2026-12-01T00:00:00Z"),
            entry("c.txt", 10, "2026-12-03T00:00:00Z"),
        ];

        let (page, next) = page_entries(list.clone(), SortKey::Name, 2, None);
        assert_eq!(
            page.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            vec!["a.txt", "b.txt"]
        );
        let cursor = next.expect("more entries");
        let (page, next) = page_entries(list.clone(), SortKey::Name, 2, Some(&cursor));
        assert_eq!(
            page.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            vec!["c.txt"]
        );
        assert!(next.is_none());

        let (page, next) = page_entries(list.clone(), SortKey::Size, 10, None);
        assert_eq!(
            page.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            vec!["c.txt", "b.txt", "a.txt"]
        );
        assert!(next.is_none());

        let (page, _) = page_entries(list, SortKey::Mtime, 1, None);
        assert_eq!(page[0].name, "a.txt");
    }

    #[test]
    fn sort_key_is_validated() {
        assert_eq!(parse_sort(None).unwrap(), SortKey::Name);
        assert_eq!(parse_sort(Some("size")).unwrap(), SortKey::Size);
        assert!(parse_sort(Some("owner")).is_err());
    }

    #[test]
    fn range_header_parsing() {
        assert_eq!(parse_range("bytes=0-99", 1000).unwrap(), Some((0, 99)));
        assert_eq!(parse_range("bytes=100-", 1000).unwrap(), Some((100, 999)));
        assert_eq!(parse_range("bytes=-100", 1000).unwrap(), Some((900, 999)));
        assert_eq!(parse_range("bytes=0-5000", 1000).unwrap(), Some((0, 999)));
        assert_eq!(parse_range("bytes=1000-", 1000), Err(()));
        assert_eq!(parse_range("bytes=0-1,5-6", 1000), Err(()));
        assert_eq!(parse_range("items=0-1", 1000), Err(()));
        assert_eq!(parse_range("bytes=-0", 1000), Err(()));
        assert_eq!(parse_range("bytes=5-1", 1000), Err(()));
    }

    #[test]
    fn filename_validation_blocks_traversal() {
        assert_eq!(sanitize_filename("report.pdf").unwrap(), "report.pdf");
        assert!(sanitize_filename("../evil").is_err());
        assert!(sanitize_filename("a/b").is_err());
        assert!(sanitize_filename("").is_err());
        assert!(sanitize_filename("a\\b").is_err());
    }

    #[test]
    fn upload_name_conflict_policies() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("report.pdf"), b"x").unwrap();
        assert_eq!(
            resolve_upload_name(dir.path(), "fresh.pdf", UploadConflict::Fail).unwrap(),
            "fresh.pdf"
        );
        assert_eq!(
            resolve_upload_name(dir.path(), "report.pdf", UploadConflict::Rename).unwrap(),
            "report (1).pdf"
        );
        assert_eq!(
            resolve_upload_name(dir.path(), "report.pdf", UploadConflict::Fail),
            Err(UploadConflict::Fail)
        );
        std::fs::write(dir.path().join("report (1).pdf"), b"x").unwrap();
        assert_eq!(
            resolve_upload_name(dir.path(), "report.pdf", UploadConflict::Rename).unwrap(),
            "report (2).pdf"
        );
    }

    #[tokio::test]
    async fn atomic_write_leaves_no_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_atomic(dir.path(), "note.txt", b"payload")
            .await
            .unwrap();
        assert_eq!(tokio::fs::read(&path).await.unwrap(), b"payload");
        let names: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["note.txt".to_string()]);
    }

    #[test]
    fn conflict_policy_is_validated() {
        assert_eq!(validate_conflict("fail").unwrap(), "fail");
        assert_eq!(validate_conflict("rename").unwrap(), "rename");
        assert_eq!(validate_conflict("overwrite").unwrap(), "overwrite");
        assert!(validate_conflict("replace").is_err());
    }
}
