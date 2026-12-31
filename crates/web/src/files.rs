//! Files module: copy/move jobs executed by the `nastra-files` helper.
//!
//! Endpoints per `docs/api.md`:
//! - `POST /api/v1/modules/files/copy` → `202 {job_id, status}`
//! - `POST /api/v1/modules/files/move` → `202 {job_id, status}`
//!
//! Both spawn `nastra-files` as a child process; its stdout JSON lines are
//! parsed into `job.progress` updates and `job.progress`/`job.finished` SSE
//! events. Allowed roots come from `/etc/nastra/files/allowed-dirs` (one
//! absolute path per line) with `NASTRA_FILES_ALLOWED_DIRS` (comma
//! separated) as the development fallback.

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use nastra_protocol::{ApiError, ErrorCode, Event, JobStatus, ModuleState};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use tokio::io::{AsyncBufReadExt, BufReader};

use crate::state::AppState;
use crate::{err, require_csrf};

/// Config file listing allowed roots, one per line (docs/security.md).
pub const ALLOWED_DIRS_FILE: &str = "/etc/nastra/files/allowed-dirs";
/// Development fallback: comma-separated roots.
pub const ALLOWED_DIRS_ENV: &str = "NASTRA_FILES_ALLOWED_DIRS";
/// Explicit helper binary location (packaging installs it beside nastra-web).
pub const HELPER_ENV: &str = "NASTRA_FILES_HELPER";

/// Body of the copy/move endpoints.
#[derive(Debug, Clone, Deserialize)]
pub struct FileOpRequest {
    pub source: String,
    pub target: String,
    #[serde(default = "default_conflict")]
    pub conflict: String,
}

fn default_conflict() -> String {
    "fail".into()
}

/// Parse the comma-separated env fallback.
pub fn parse_allowed_dirs_env(value: &str) -> Vec<PathBuf> {
    value
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .collect()
}

/// Load allowed roots: the config file wins, the env var is the fallback.
pub fn allowed_dirs() -> Vec<PathBuf> {
    if let Ok(text) = std::fs::read_to_string(ALLOWED_DIRS_FILE) {
        let dirs: Vec<PathBuf> = text
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.starts_with('#'))
            .map(PathBuf::from)
            .collect();
        if !dirs.is_empty() {
            return dirs;
        }
    }
    std::env::var(ALLOWED_DIRS_ENV)
        .ok()
        .as_deref()
        .map(parse_allowed_dirs_env)
        .unwrap_or_default()
}

/// Locate the helper binary: env override, else beside the current exe.
pub fn helper_path() -> PathBuf {
    if let Ok(path) = std::env::var(HELPER_ENV) {
        return PathBuf::from(path);
    }
    let mut exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("nastra-web"));
    exe.set_file_name("nastra-files");
    exe
}

/// One JSON line emitted by the helper.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum HelperLine {
    Progress {
        percent: f64,
    },
    Result {
        status: String,
        #[serde(default)]
        message: Option<String>,
    },
}

/// Parse one helper stdout line; unknown lines are ignored.
pub fn parse_helper_line(line: &str) -> Option<HelperLine> {
    serde_json::from_str(line.trim()).ok()
}

/// Validate a request against the allowed roots. Returns canonical source
/// and target paths, or an API error.
pub fn validate_request(
    req: &FileOpRequest,
    allowed: &[PathBuf],
) -> Result<(PathBuf, PathBuf), ApiError> {
    for path in [&req.source, &req.target] {
        if path.contains("..") {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "path must not contain '..'",
            ));
        }
    }
    let canonical_allowed: Vec<PathBuf> = allowed
        .iter()
        .filter_map(|d| d.canonicalize().ok())
        .collect();
    if canonical_allowed.is_empty() {
        return Err(ApiError::new(
            ErrorCode::ModuleUnavailable,
            "no allowed directories configured",
        ));
    }
    let source = Path::new(&req.source)
        .canonicalize()
        .map_err(|_| ApiError::new(ErrorCode::InvalidRequest, "source path not found"))?;
    if !canonical_allowed
        .iter()
        .any(|root| source.starts_with(root))
    {
        return Err(ApiError::new(
            ErrorCode::InvalidRequest,
            "source path outside allowed directories",
        ));
    }
    let target_parent = Path::new(&req.target)
        .parent()
        .ok_or_else(|| ApiError::new(ErrorCode::InvalidRequest, "target path invalid"))?
        .canonicalize()
        .map_err(|_| ApiError::new(ErrorCode::InvalidRequest, "target directory not found"))?;
    if !canonical_allowed
        .iter()
        .any(|root| target_parent.starts_with(root))
    {
        return Err(ApiError::new(
            ErrorCode::InvalidRequest,
            "target path outside allowed directories",
        ));
    }
    Ok((
        source,
        target_parent.join(
            Path::new(&req.target)
                .file_name()
                .ok_or_else(|| ApiError::new(ErrorCode::InvalidRequest, "target path invalid"))?,
        ),
    ))
}

/// Shared handler for copy and move.
async fn run_op(
    state: AppState,
    mode: &'static str,
    headers: HeaderMap,
    Json(req): Json<FileOpRequest>,
) -> Response {
    if let Err(response) = require_csrf(&headers, &state).await {
        return response;
    }
    // Module gate: unavailable or disabled by the user.
    let module = state.modules.read().unwrap().get("files").cloned();
    match module.as_ref().map(|m| m.state) {
        Some(ModuleState::Unavailable) => {
            let reason = module
                .as_ref()
                .and_then(|m| m.reason.clone())
                .unwrap_or_else(|| "no allowed directories configured".into());
            return err(
                StatusCode::SERVICE_UNAVAILABLE,
                ErrorCode::ModuleUnavailable,
                reason,
            );
        }
        Some(ModuleState::Disabled) => {
            return err(
                StatusCode::FORBIDDEN,
                ErrorCode::ModuleDisabled,
                "files module is disabled",
            );
        }
        None => {
            return err(
                StatusCode::SERVICE_UNAVAILABLE,
                ErrorCode::ModuleUnavailable,
                "files module not registered",
            );
        }
        _ => {}
    }

    let allowed = allowed_dirs();
    let (source, target) = match validate_request(&req, &allowed) {
        Ok(pair) => pair,
        Err(e) => return (StatusCode::BAD_REQUEST, Json(e)).into_response(),
    };

    let job = match state
        .create_job(format!("files.{mode}"), target.display().to_string())
        .await
    {
        Ok(job) => job,
        Err(e) => {
            tracing::error!(%e, "failed to create files job");
            return err(
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                "internal storage error",
            );
        }
    };

    let spawn_state = state.clone();
    let job_id = job.id.clone();
    let allowed_joined = allowed
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(",");
    let helper = helper_path();
    tokio::spawn(async move {
        if let Err(e) = run_helper(
            &spawn_state,
            helper,
            &job_id,
            mode,
            &source,
            &target,
            &req.conflict,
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

    let body = serde_json::json!({ "job_id": job.id, "status": job.status });
    (StatusCode::ACCEPTED, Json(body)).into_response()
}

/// Spawn the helper, stream progress, and finish the job.
// Every argument is a distinct concern of the helper protocol (paths,
// job plumbing, permission string); bundling them would obscure the call
// sites more than the long signature does.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_helper(
    state: &AppState,
    helper: PathBuf,
    job_id: &str,
    mode: &str,
    source: &Path,
    target: &Path,
    conflict: &str,
    allowed_joined: &str,
) -> Result<(), std::io::Error> {
    let mut child = tokio::process::Command::new(&helper)
        .arg("--src")
        .arg(source)
        .arg("--dst")
        .arg(target)
        .arg("--mode")
        .arg(mode)
        .arg("--allowed-dirs")
        .arg(allowed_joined)
        .arg("--conflict")
        .arg(conflict)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;

    let _ = state
        .db
        .update_job(
            job_id,
            JobStatus::Running,
            None,
            None,
            None,
            None,
            now_seconds(),
        )
        .await;

    // Drain stderr concurrently so a chatty helper can never block on a
    // full pipe buffer. Spawn before touching stdout.
    let stderr_task = child.stderr.take().map(|mut stderr| {
        tokio::spawn(async move {
            use tokio::io::AsyncReadExt;
            let mut buf = String::new();
            let _ = stderr.read_to_string(&mut buf).await;
            buf
        })
    });

    let mut error_message: Option<String> = None;
    if let Some(stdout) = child.stdout.take() {
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            match parse_helper_line(&line) {
                Some(HelperLine::Progress { percent }) => {
                    let clamped = percent.clamp(0.0, 100.0) as u8;
                    let _ = state
                        .db
                        .update_job(
                            job_id,
                            JobStatus::Running,
                            Some(clamped),
                            None,
                            None,
                            None,
                            now_seconds(),
                        )
                        .await;
                    if let Some(job) = state.job(job_id).await.ok().flatten() {
                        state.emit_event(Event::JobProgress { job });
                    }
                }
                Some(HelperLine::Result { status, message }) if status != "ok" => {
                    error_message =
                        Some(message.unwrap_or_else(|| format!("helper reported {status}")));
                }
                Some(HelperLine::Result { .. }) => {}
                None => {}
            }
        }
    }
    let status = child.wait().await?;
    if let Some(task) = stderr_task {
        let text = task.await.unwrap_or_default();
        if !text.trim().is_empty() {
            tracing::debug!(target = %target.display(), stderr = %text.trim(), "files helper stderr");
        }
    }

    if status.success() && error_message.is_none() {
        let _ = state.finish_job(job_id, JobStatus::Succeeded, None).await;
    } else {
        let message = error_message.unwrap_or_else(|| format!("helper exited with {status}"));
        let _ = state
            .finish_job(job_id, JobStatus::Failed, Some(message))
            .await;
    }
    Ok(())
}

fn now_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// `POST /api/v1/modules/files/copy`
pub async fn files_copy(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Json<FileOpRequest>,
) -> Response {
    run_op(state, "copy", headers, body).await
}

/// `POST /api/v1/modules/files/move`
pub async fn files_move(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Json<FileOpRequest>,
) -> Response {
    run_op(state, "move", headers, body).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_env_allowed_dirs() {
        let dirs = parse_allowed_dirs_env("/srv/data, /srv/media ,");
        assert_eq!(
            dirs,
            vec![PathBuf::from("/srv/data"), PathBuf::from("/srv/media")]
        );
        assert!(parse_allowed_dirs_env("").is_empty());
    }

    #[test]
    fn parses_helper_lines() {
        assert!(matches!(
            parse_helper_line(r#"{"type":"progress","percent":42.5}"#),
            Some(HelperLine::Progress { percent }) if (percent - 42.5).abs() < 0.01
        ));
        assert!(matches!(
            parse_helper_line(r#"{"type":"result","status":"ok"}"#),
            Some(HelperLine::Result { status, .. }) if status == "ok"
        ));
        assert!(parse_helper_line("nonsense").is_none());
    }

    #[test]
    fn rejects_traversal_in_request() {
        let req = FileOpRequest {
            source: "/srv/../etc/passwd".into(),
            target: "/srv/data/out".into(),
            conflict: "fail".into(),
        };
        let dir = tempfile::tempdir().unwrap();
        let result = validate_request(&req, &[dir.path().to_path_buf()]);
        assert!(result.is_err());
    }

    #[test]
    fn rejects_outside_allowed_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let req = FileOpRequest {
            source: "/etc/passwd".into(),
            target: "/etc/passwd-copy".into(),
            conflict: "fail".into(),
        };
        let result = validate_request(&req, &[dir.path().to_path_buf()]);
        assert!(result.is_err());
    }

    #[test]
    fn accepts_paths_inside_allowed_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("in.txt");
        std::fs::write(&src, b"x").unwrap();
        let req = FileOpRequest {
            source: src.display().to_string(),
            target: dir.path().join("out.txt").display().to_string(),
            conflict: "fail".into(),
        };
        let (source, target) = validate_request(&req, &[dir.path().to_path_buf()]).unwrap();
        assert_eq!(source, src.canonicalize().unwrap());
        assert_eq!(target, dir.path().canonicalize().unwrap().join("out.txt"));
    }

    #[test]
    fn empty_allowed_dirs_report_unavailable() {
        let req = FileOpRequest {
            source: "/x".into(),
            target: "/y".into(),
            conflict: "fail".into(),
        };
        let result = validate_request(&req, &[]);
        assert_eq!(result.unwrap_err().code, ErrorCode::ModuleUnavailable);
    }
}
