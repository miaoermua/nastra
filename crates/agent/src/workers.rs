//! Controlled `nastra-files` worker launches (P2-C).
//!
//! The agent never accepts a command line from `nastra-web`: it receives a
//! constrained task description (paths, mode, conflict policy, drop-target
//! UID) and builds the argv itself. The drop-target UID is verified against
//! the system user database and must be a real non-root account; paths are
//! checked against the agent's **own** allowed-dirs configuration, not the
//! caller's claim. The worker process drops privileges in the forked child
//! before `exec` (see [`crate::spawn`]), so it never runs — or touches data
//! — as root.

use crate::dispatch::FileWorkerTask;
use crate::spawn;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Config file listing allowed roots, one per line (docs/security.md). The
/// agent reads this itself; the web layer's list is never trusted.
pub const ALLOWED_DIRS_FILE: &str = "/etc/nastra/files/allowed-dirs";
/// Development fallback: comma-separated roots.
pub const ALLOWED_DIRS_ENV: &str = "NASTRA_FILES_ALLOWED_DIRS";

/// Load the allowed roots the agent enforces.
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
        .map(|value| {
            value
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default()
}

/// Canonicalize and verify every allowed dir (must exist, must be a real
/// directory). Symlinked allowed dirs are resolved once here so the helper
/// and the containment check agree on the same roots.
pub fn parse_allowed_dirs(dirs: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    if dirs.is_empty() {
        return Err("no allowed dirs configured".to_string());
    }
    let mut out = Vec::new();
    for dir in dirs {
        let canonical = dir
            .canonicalize()
            .map_err(|e| format!("allowed dir {} unreadable: {e}", dir.display()))?;
        if !canonical.is_dir() {
            return Err(format!("allowed dir {} is not a directory", dir.display()));
        }
        out.push(canonical);
    }
    Ok(out)
}

/// Canonical-prefix containment check for one path.
pub fn path_within(path: &Path, allowed: &[PathBuf]) -> bool {
    let Ok(canonical) = path.canonicalize() else {
        return false;
    };
    allowed.iter().any(|root| canonical.starts_with(root))
}

/// Production worker launcher: validate, drop, exec.
#[derive(Debug, Default, Clone)]
pub struct AgentFileWorkers {
    /// Override for tests: an explicit allowed-dirs list instead of the config file.
    allowed: Option<Vec<PathBuf>>,
    /// Override for tests: an explicit helper binary path.
    helper: Option<PathBuf>,
}

impl AgentFileWorkers {
    /// Production launcher reading its configuration from the standard paths.
    pub fn new() -> Self {
        Self {
            allowed: None,
            helper: None,
        }
    }

    #[cfg(test)]
    fn with_sources(allowed: Option<Vec<PathBuf>>, helper: Option<PathBuf>) -> Self {
        Self { allowed, helper }
    }

    fn roots(&self) -> Result<Vec<PathBuf>, String> {
        match &self.allowed {
            Some(dirs) => parse_allowed_dirs(dirs),
            None => parse_allowed_dirs(&allowed_dirs()),
        }
    }

    fn helper_binary(&self) -> PathBuf {
        self.helper.clone().unwrap_or_else(spawn::helper_path)
    }
}

impl crate::dispatch::FileWorkerLauncher for AgentFileWorkers {
    fn run(&self, task: &FileWorkerTask) -> Result<(), String> {
        let allowed = self.roots()?;
        if !path_within(&task.source, &allowed) {
            return Err(format!(
                "source outside allowed dirs: {}",
                task.source.display()
            ));
        }
        let dst_parent = task.target.parent().unwrap_or(Path::new("/"));
        if !path_within(dst_parent, &allowed) {
            return Err(format!(
                "target outside allowed dirs: {}",
                task.target.display()
            ));
        }
        if !spawn::is_valid_worker_uid(task.run_as_uid) {
            return Err(format!(
                "run-as UID {} is not a valid non-root user",
                task.run_as_uid
            ));
        }
        let helper = self.helper_binary();
        let allowed_joined = allowed
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(",");
        let mut command = Command::new(&helper);
        command
            .arg("--src")
            .arg(&task.source)
            .arg("--dst")
            .arg(&task.target)
            .arg("--mode")
            .arg(&task.mode)
            .arg("--allowed-dirs")
            .arg(&allowed_joined)
            .arg("--conflict")
            .arg(&task.conflict)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // The centralized drop runs in the forked child before exec, so the
        // helper starts unprivileged; inherited pipes still carry progress.
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            let uid = task.run_as_uid;
            unsafe {
                command
                    .pre_exec(move || spawn::drop_privileges(uid).map_err(std::io::Error::other));
            }
        }
        let child = command
            .spawn()
            .map_err(|e| format!("nastra-files spawn failed: {e}"))?;
        let output = child
            .wait_with_output()
            .map_err(|e| format!("nastra-files wait failed: {e}"))?;
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        if !output.status.success() {
            let reason = stdout
                .lines()
                .rev()
                .filter_map(|line| serde_json::from_str::<serde_json::Value>(line.trim()).ok())
                .find_map(|value| {
                    value
                        .get("message")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string)
                })
                .unwrap_or_else(|| {
                    format!("nastra-files exited with {status}", status = output.status)
                });
            return Err(reason);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dispatch::FileWorkerLauncher;

    #[test]
    fn allowed_dirs_must_exist_and_be_directories() {
        let dir = tempfile::tempdir().unwrap();
        let parsed = parse_allowed_dirs(&[dir.path().to_path_buf()]).unwrap();
        assert_eq!(parsed.len(), 1);
        assert!(parse_allowed_dirs(&[]).is_err());
        assert!(parse_allowed_dirs(&[PathBuf::from("/definitely/not/here")]).is_err());
    }

    #[test]
    fn containment_is_prefix_based() {
        let dir = tempfile::tempdir().unwrap();
        let allowed = vec![dir.path().canonicalize().unwrap()];
        let inside = dir.path().join("notes.txt");
        std::fs::write(&inside, b"x").unwrap();
        assert!(path_within(&inside, &allowed));
        assert!(!path_within(Path::new("/etc/passwd"), &allowed));
    }

    #[test]
    fn launcher_refuses_paths_outside_its_own_allowed_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let launcher = AgentFileWorkers::with_sources(
            Some(vec![dir.path().to_path_buf()]),
            Some(dir.path().join("nastra-files-missing")),
        );
        let task = FileWorkerTask {
            source: PathBuf::from("/etc/passwd"),
            target: dir.path().join("out.txt"),
            mode: "copy".into(),
            conflict: "fail".into(),
            run_as_uid: 1000,
        };
        let err = launcher.run(&task).unwrap_err();
        assert!(err.contains("outside allowed dirs"), "{err}");
    }

    #[test]
    fn launcher_refuses_invalid_uids_before_spawning() {
        let dir = tempfile::tempdir().unwrap();
        // Source must exist and stay inside the allowed dirs so the path
        // checks pass and the UID check is what refuses the launch.
        std::fs::write(dir.path().join("a.txt"), b"x").unwrap();
        let launcher = AgentFileWorkers::with_sources(
            Some(vec![dir.path().to_path_buf()]),
            Some(dir.path().join("nastra-files-missing")),
        );
        let task = FileWorkerTask {
            source: dir.path().join("a.txt"),
            target: dir.path().join("b.txt"),
            mode: "copy".into(),
            conflict: "fail".into(),
            run_as_uid: 0,
        };
        let err = launcher.run(&task).unwrap_err();
        assert!(err.contains("not a valid non-root user"), "{err}");
    }
}
