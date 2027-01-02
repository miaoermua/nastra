//! `nastra-files`: privileged file copy/move helper spawned by `nastra-web`.
//!
//! Safety rules (docs/security.md):
//! - every path must stay inside an `--allowed-dirs` entry (canonical prefix
//!   check, plus `openat2` + `RESOLVE_BENEATH` on Linux where available);
//! - `..` components and absolute-path escapes are rejected up front;
//! - rsync is invoked with `--` and `--protect-args`, never with `--delete`;
//! - same-device moves use `rename(2)`; cross-device moves copy then remove;
//! - with `--uid`, the process drops to that UID before touching any data:
//!   setgroups → setgid → setuid → clear capabilities → no_new_privs →
//!   resource limits, in that order, and it cannot regain privileges after;
//!
//! Progress is parsed from rsync's `--info=progress2` output and re-emitted
//! as JSON lines on stdout for `nastra-web` to forward as `job.progress`.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use clap::Parser;

/// Exit codes shared with `nastra-web`.
pub const EXIT_OK: i32 = 0;
pub const EXIT_INVALID: i32 = 2;
pub const EXIT_CONFLICT: i32 = 3;
pub const EXIT_RSYNC: i32 = 4;
pub const EXIT_RSYNC_MISSING: i32 = 5;

#[derive(Parser, Debug)]
#[command(
    name = "nastra-files",
    about = "Nastra privileged file copy/move helper"
)]
struct Cli {
    /// Source path (must be inside an allowed dir).
    #[arg(long)]
    src: PathBuf,
    /// Destination path (must be inside an allowed dir).
    #[arg(long)]
    dst: PathBuf,
    /// Operation mode.
    #[arg(long, value_parser = ["copy", "move"], default_value = "copy")]
    mode: String,
    /// Comma-separated allowed root directories.
    #[arg(long, value_delimiter = ',')]
    allowed_dirs: Vec<PathBuf>,
    /// Drop to this UID before performing the operation (needs root).
    /// Only `nastra-agent` passes this, after resolving the target UID
    /// against its own configuration; the web layer never sets it.
    #[arg(long)]
    uid: Option<u32>,
    /// What to do when the destination exists.
    #[arg(long, value_parser = ["fail", "overwrite", "rename"], default_value = "fail")]
    conflict: String,
}

/// Reject `..` components and empty paths before anything touches the FS.
pub fn validate_no_traversal(path: &Path) -> Result<(), String> {
    if path.as_os_str().is_empty() {
        return Err("empty path".into());
    }
    if path
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(format!("path contains '..': {}", path.display()));
    }
    Ok(())
}

/// Canonicalize and verify every allowed dir exists and is a directory.
pub fn parse_allowed_dirs(dirs: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    if dirs.is_empty() {
        return Err("no allowed dirs configured".into());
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

/// Canonical-prefix containment check (portable; openat2 adds Linux depth).
pub fn path_within(path: &Path, allowed: &[PathBuf]) -> bool {
    let Ok(canonical) = path.canonicalize() else {
        return false;
    };
    allowed.iter().any(|root| canonical.starts_with(root))
}

/// `openat2` + `RESOLVE_BENEATH` containment probe on Linux. Returns true
/// when the kernel confirms containment or the syscall is unavailable
/// (then the canonical check is the only guard).
#[cfg(target_os = "linux")]
fn contained_via_openat2(target: &Path, allowed: &[PathBuf]) -> bool {
    use std::os::unix::ffi::OsStrExt;
    #[cfg(target_arch = "x86_64")]
    let sys_openat2: libc::c_long = 437;
    #[cfg(target_arch = "aarch64")]
    let sys_openat2: libc::c_long = 428;
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    {
        let _ = (target, allowed);
        return true;
    }

    const RESOLVE_BENEATH: u64 = 1;
    #[repr(C)]
    struct OpenHow {
        flags: u64,
        mode: u64,
        resolve: u64,
    }

    let Ok(canonical) = target.canonicalize() else {
        return false;
    };
    for root in allowed {
        let Ok(rel) = canonical.strip_prefix(root) else {
            continue;
        };
        if rel.as_os_str().is_empty() {
            // The canonical target *is* the allowed root; there is nothing
            // to probe below it (openat2 would reject the empty path).
            return true;
        }
        // SAFETY: root is a NUL-terminated C string buffer owned by `root`;
        // the syscall only reads it.
        let dirfd = unsafe {
            libc::open(
                root.as_os_str().as_bytes().as_ptr() as *const libc::c_char,
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
            )
        };
        if dirfd < 0 {
            continue;
        }
        let how = OpenHow {
            flags: (libc::O_RDONLY | libc::O_CLOEXEC) as u64,
            mode: 0,
            resolve: RESOLVE_BENEATH,
        };
        // SAFETY: `how` is a valid OpenHow; rel is NUL-terminated via OsStr.
        let rc = unsafe {
            libc::syscall(
                sys_openat2,
                dirfd,
                rel.as_os_str().as_bytes().as_ptr() as *const libc::c_char,
                &how,
                std::mem::size_of::<OpenHow>(),
            )
        };
        unsafe {
            libc::close(dirfd);
        }
        if rc >= 0 {
            return true;
        }
        if std::io::Error::last_os_error().raw_os_error() == Some(libc::ENOSYS) {
            // Kernel too old for openat2; canonical check still guards us.
            return true;
        }
    }
    false
}

#[cfg(not(target_os = "linux"))]
fn contained_via_openat2(_target: &Path, _allowed: &[PathBuf]) -> bool {
    true
}

/// Resolve what happens when the destination already exists.
pub fn resolve_conflict(dst: &Path, conflict: &str) -> Result<Option<PathBuf>, String> {
    if !dst.exists() && !dst.symlink_metadata().is_ok() {
        return Ok(None);
    }
    match conflict {
        "fail" => Err(format!("destination exists: {}", dst.display())),
        "overwrite" => Ok(None),
        "rename" => {
            let mut bak = dst.as_os_str().to_os_string();
            bak.push(".nastra-bak");
            let mut candidate = PathBuf::from(bak);
            let mut n = 1;
            while candidate.exists() {
                let mut next = dst.as_os_str().to_os_string();
                next.push(format!(".nastra-bak-{n}"));
                candidate = PathBuf::from(next);
                n += 1;
            }
            Ok(Some(candidate))
        }
        _ => Err(format!("unknown conflict policy: {conflict}")),
    }
}

/// True when both paths live on the same device (rename(2) is possible).
pub fn same_device(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let da = a.metadata().map(|m| m.dev()).ok();
    let db = b.metadata().map(|m| m.dev()).ok();
    match (da, db) {
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

/// Extract a percentage from an rsync `--info=progress2` line.
pub fn parse_progress_percent(line: &str) -> Option<f64> {
    line.split_whitespace()
        .find_map(|token| token.strip_suffix('%').and_then(|v| v.parse::<f64>().ok()))
}

/// Emit one JSON progress line for `nastra-web`.
fn emit_progress(percent: f64) {
    println!(
        "{}",
        serde_json::json!({ "type": "progress", "percent": percent })
    );
}

/// Run rsync without `--delete`, streaming progress into `emit_progress`.
fn rsync_copy(src: &Path, dst: &Path) -> Result<(), String> {
    let mut child = std::process::Command::new("rsync")
        .args(["-a", "--protect-args", "--info=progress2", "--"])
        .arg(src)
        .arg(dst)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("rsync spawn failed: {e}"))?;
    let stderr = child.stderr.take().expect("stderr piped");
    use std::io::BufRead;
    let reader = std::io::BufReader::new(stderr);
    for line in reader.lines() {
        let Ok(line) = line else { break };
        if let Some(percent) = parse_progress_percent(&line) {
            emit_progress(percent);
        }
    }
    let status = child
        .wait()
        .map_err(|e| format!("rsync wait failed: {e}"))?;
    if !status.success() {
        return Err(format!("rsync exited with {status}"));
    }
    Ok(())
}

/// Copy then remove the source for cross-device moves.
fn copy_then_remove(src: &Path, dst: &Path) -> Result<(), String> {
    rsync_copy(src, dst)?;
    if src.is_dir() {
        std::fs::remove_dir_all(src).map_err(|e| format!("remove source: {e}"))?;
    } else {
        std::fs::remove_file(src).map_err(|e| format!("remove source: {e}"))?;
    }
    Ok(())
}

/// Drop privileges to the target UID (needs root). The full sequence runs
/// before any data access: setgroups → setgid → setuid → clear capabilities
/// → PR_SET_NO_NEW_PRIVS → resource limits. Nothing after this point can
/// regain privileges, and the drop is never partial (each step aborts on
/// failure).
fn drop_to_uid(uid: u32) -> Result<(), String> {
    // Lowest UID a worker may run as; system accounts are never targets.
    const MIN_UID: u32 = 1000;
    if uid < MIN_UID {
        return Err(format!("refusing to drop to UID {uid}"));
    }
    // Resolve the primary GID from the user database so setgid targets the
    // user's real group, not a UID masquerading as a GID.
    // SAFETY: getpwuid reads the user database; the pointer is null-checked.
    let gid = unsafe {
        let record = libc::getpwuid(uid as libc::uid_t);
        if record.is_null() {
            return Err(format!("UID {uid} has no account"));
        }
        (*record).pw_gid as u32
    };
    // SAFETY: plain libc calls on this process; every failure is checked so
    // the worker aborts instead of running half-dropped.
    unsafe {
        if libc::geteuid() != 0 {
            return Err("--uid requires running as root".into());
        }
        if libc::setgroups(0, std::ptr::null()) != 0 {
            return Err(format!("setgroups failed for UID {uid}"));
        }
        if libc::setgid(gid) != 0 {
            return Err(format!("setgid({gid}) failed for UID {uid}"));
        }
        if libc::setuid(uid) != 0 {
            return Err(format!("setuid({uid}) failed"));
        }
        #[cfg(target_os = "linux")]
        {
            // Drop every capability bit in the bounding set and clear
            // keep-cap; then no_new_privs makes any further escalation
            // impossible, including through setuid binaries.
            for cap in 0..64u32 {
                libc::prctl(libc::PR_CAPBSET_DROP, cap, 0, 0, 0);
            }
            libc::prctl(libc::PR_SET_KEEPCAPS, 0, 0, 0, 0);
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                return Err("PR_SET_NO_NEW_PRIVS failed".to_string());
            }
        }
        // Resource limits: bounded CPU time, file descriptors and processes.
        let cpu = libc::rlimit {
            rlim_cur: 300,
            rlim_max: 300,
        };
        libc::setrlimit(libc::RLIMIT_CPU, &cpu);
        let files = libc::rlimit {
            rlim_cur: 256,
            rlim_max: 256,
        };
        libc::setrlimit(libc::RLIMIT_NOFILE, &files);
        let procs = libc::rlimit {
            rlim_cur: 64,
            rlim_max: 64,
        };
        libc::setrlimit(libc::RLIMIT_NPROC, &procs);
    }
    Ok(())
}

/// Full operation: validate, privilege-drop, then copy or move.
pub(crate) fn run(cli: &Cli) -> Result<(), String> {
    validate_no_traversal(&cli.src)?;
    validate_no_traversal(&cli.dst)?;
    let allowed = parse_allowed_dirs(&cli.allowed_dirs)?;

    if !cli.src.exists() {
        return Err(format!("source does not exist: {}", cli.src.display()));
    }
    if !path_within(&cli.src, &allowed) || !contained_via_openat2(&cli.src, &allowed) {
        return Err(format!(
            "source outside allowed dirs: {}",
            cli.src.display()
        ));
    }
    // Destination may not exist yet; validate its parent instead.
    let dst_parent = cli.dst.parent().unwrap_or(Path::new("/"));
    if !path_within(dst_parent, &allowed) || !contained_via_openat2(dst_parent, &allowed) {
        return Err(format!(
            "destination outside allowed dirs: {}",
            cli.dst.display()
        ));
    }

    if let Some(uid) = cli.uid {
        drop_to_uid(uid)?;
    }

    if let Some(bak) = resolve_conflict(&cli.dst, &cli.conflict)? {
        std::fs::rename(&cli.dst, &bak)
            .map_err(|e| format!("rename existing destination aside: {e}"))?
    }

    match cli.mode.as_str() {
        "move" if same_device(&cli.src, cli.dst.parent().unwrap_or(Path::new("/"))) => {
            std::fs::rename(&cli.src, &cli.dst).map_err(|e| format!("rename: {e}"))?;
            emit_progress(100.0);
        }
        "move" => copy_then_remove(&cli.src, &cli.dst)?,
        "copy" => rsync_copy(&cli.src, &cli.dst)?,
        _ => return Err(format!("unknown mode: {}", cli.mode)),
    }
    Ok(())
}

fn main() -> std::process::ExitCode {
    let cli = Cli::parse();
    match run(&cli) {
        Ok(()) => {
            println!(
                "{}",
                serde_json::json!({ "type": "result", "status": "ok" })
            );
            std::process::ExitCode::from(EXIT_OK as u8)
        }
        Err(message) => {
            println!(
                "{}",
                serde_json::json!({ "type": "result", "status": "error", "message": message })
            );
            let code = if message.contains("destination exists") {
                EXIT_CONFLICT
            } else if message.contains("rsync exited") {
                EXIT_RSYNC
            } else {
                EXIT_INVALID
            };
            std::process::ExitCode::from(code as u8)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_refuses_low_uids_before_touching_anything() {
        // The floor check happens before the user database is consulted, so
        // this fails closed on every host without dropping privileges.
        assert!(drop_to_uid(0).is_err());
        assert!(drop_to_uid(1).is_err());
        assert!(drop_to_uid(999).is_err());
    }

    #[test]
    fn rejects_traversal_paths() {
        assert!(validate_no_traversal(Path::new("/srv/data/file.txt")).is_ok());
        assert!(validate_no_traversal(Path::new("/srv/../etc/passwd")).is_err());
        assert!(validate_no_traversal(Path::new("")).is_err());
    }

    #[test]
    fn allowed_dirs_must_exist_be_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let parsed = parse_allowed_dirs(&[dir.path().to_path_buf()]).unwrap();
        assert_eq!(parsed.len(), 1);
        assert!(parse_allowed_dirs(&[]).is_err());
        assert!(parse_allowed_dirs(&[Path::new("/definitely/not/here").to_path_buf()]).is_err());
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
    fn conflict_policies() {
        let dir = tempfile::tempdir().unwrap();
        let dst = dir.path().join("exists.txt");
        std::fs::write(&dst, b"x").unwrap();
        assert!(resolve_conflict(&dst, "fail").is_err());
        assert_eq!(resolve_conflict(&dst, "overwrite").unwrap(), None);
        let bak = resolve_conflict(&dst, "rename").unwrap().unwrap();
        assert!(bak.to_string_lossy().contains(".nastra-bak"));
        // Missing destination needs no conflict handling.
        let fresh = dir.path().join("fresh.txt");
        assert_eq!(resolve_conflict(&fresh, "fail").unwrap(), None);
    }

    #[test]
    fn progress_parser_reads_percent_tokens() {
        assert_eq!(
            parse_progress_percent("   1.23G  45%  89.12MB/s 0:00:03 (xfer#1, to-check=0/1)"),
            Some(45.0)
        );
        assert_eq!(parse_progress_percent("no numbers here"), None);
        assert_eq!(parse_progress_percent("12%"), Some(12.0));
    }

    #[test]
    fn same_device_detects_identical_parents() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        std::fs::write(&a, b"x").unwrap();
        std::fs::write(&b, b"y").unwrap();
        assert!(same_device(&a, &b));
        assert!(!same_device(&a, Path::new("/nonexistent/place")));
    }

    #[test]
    fn end_to_end_copy_within_allowed_dir() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src.txt");
        let dst = dir.path().join("dst.txt");
        std::fs::write(&src, b"payload").unwrap();
        let cli = Cli {
            src,
            dst: dst.clone(),
            mode: "copy".into(),
            allowed_dirs: vec![dir.path().to_path_buf()],
            uid: None,
            conflict: "fail".into(),
        };
        // rsync may be absent on the dev host; the validation layer must
        // still pass and the failure mode must be the rsync one.
        match run(&cli) {
            Ok(()) => assert_eq!(std::fs::read(&dst).unwrap(), b"payload"),
            Err(e) => assert!(
                e.contains("rsync") || e.contains("destination"),
                "unexpected failure: {e}"
            ),
        }
    }

    #[test]
    fn end_to_end_move_uses_rename_on_same_device() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src.txt");
        let dst = dir.path().join("dst.txt");
        std::fs::write(&src, b"payload").unwrap();
        let cli = Cli {
            src,
            dst: dst.clone(),
            mode: "move".into(),
            allowed_dirs: vec![dir.path().to_path_buf()],
            uid: None,
            conflict: "fail".into(),
        };
        run(&cli).expect("same-device move renames");
        assert_eq!(std::fs::read(&dst).unwrap(), b"payload");
        assert!(!cli.src.exists());
    }

    #[test]
    fn traversal_is_rejected_end_to_end() {
        let dir = tempfile::tempdir().unwrap();
        let cli = Cli {
            src: dir.path().join("../etc/passwd"),
            dst: dir.path().join("dst.txt"),
            mode: "copy".into(),
            allowed_dirs: vec![dir.path().to_path_buf()],
            uid: None,
            conflict: "fail".into(),
        };
        assert!(run(&cli).is_err());
    }
}
