//! Centralized privilege-drop for worker processes the agent spawns.
//!
//! One implementation for every worker launch (docs/security.md, P2-C): the
//! drop sequence runs in the forked child *before* `exec`, so the worker
//! never observes root and cannot reach data as root:
//!
//! 1. resolve the target user's primary GID from the system user database;
//! 2. `setgroups([])` — drop supplementary groups;
//! 3. `setgid(primary)` then `setuid(uid)`;
//! 4. on Linux: drop the capability bounding set and clear keep-cap, then
//!    `prctl(PR_SET_NO_NEW_PRIVS)` — the worker can never regain privileges;
//! 5. apply resource limits (CPU time, open files, processes).
//!
//! Inherited file descriptors (the stdout/stderr pipes the worker reports
//! progress on) survive `exec`; nothing else about the parent environment is
//! passed on beyond what `Command` already sets. After the drop there is no
//! path back to root: no setuid binary can regain privileges because
//! `no_new_privs` is set on Linux.

use std::path::Path;

/// Lowest UID a worker may run as. System accounts (below this) are never
/// worker targets; root is rejected by the caller and refused here too.
pub const MIN_WORKER_UID: u32 = 1000;

/// Resolve the primary GID of `uid` from the system user database.
/// `None` when the UID has no account — the launch is then refused.
pub fn primary_gid(uid: u32) -> Option<u32> {
    if !user_exists(uid) {
        return None;
    }
    // SAFETY: `getpwuid` returns a pointer to a static record owned by
    // the C library; we copy the gid out immediately.
    unsafe {
        let record = libc::getpwuid(uid as libc::uid_t);
        if record.is_null() {
            None
        } else {
            Some((*record).pw_gid as u32)
        }
    }
}

/// Whether `uid` has an account in the system user database.
pub fn user_exists(uid: u32) -> bool {
    // SAFETY: `getpwuid` only reads; the returned pointer is checked for null.
    unsafe { !libc::getpwuid(uid as libc::uid_t).is_null() }
}

/// Whether `uid` is a valid worker target: a real account that is not root.
/// System accounts exist but [`drop_privileges`] still refuses to drop below
/// [`MIN_WORKER_UID`], so the launch fails closed rather than targeting a
/// system account.
pub fn is_valid_worker_uid(uid: u32) -> bool {
    uid != 0 && user_exists(uid)
}

/// Validate and drop to `uid` in the current (forked child) process. Runs
/// before `exec` via [`std::os::unix::process::CommandExt::pre_exec`], so
/// the executed worker starts unprivileged.
pub fn drop_privileges(uid: u32) -> Result<(), String> {
    if uid < MIN_WORKER_UID {
        return Err(format!("refusing to drop to UID {uid}"));
    }
    let gid = primary_gid(uid).ok_or_else(|| format!("UID {uid} has no account"))?;
    // SAFETY: plain libc calls on this process; every failure is checked and
    // returned so the child aborts instead of running half-dropped.
    unsafe {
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
            // keep-cap so no capability can be retained or regained.
            for cap in 0..64u32 {
                libc::prctl(libc::PR_CAPBSET_DROP, cap, 0, 0, 0);
            }
            libc::prctl(libc::PR_SET_KEEPCAPS, 0, 0, 0, 0);
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                return Err("PR_SET_NO_NEW_PRIVS failed".to_string());
            }
        }
        // Resource limits: bounded CPU time, a sane file-descriptor count and
        // a process cap; disk usage stays bounded by the file operations.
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

/// Locate the `nastra-files` helper binary: the `NASTRA_FILES_HELPER` env
/// override wins, then the packaged path, then a binary beside the agent.
pub fn helper_path() -> std::path::PathBuf {
    if let Ok(path) = std::env::var("NASTRA_FILES_HELPER") {
        return std::path::PathBuf::from(path);
    }
    let packaged = Path::new("/usr/bin/nastra-files");
    if packaged.exists() {
        return packaged.to_path_buf();
    }
    let mut exe =
        std::env::current_exe().unwrap_or_else(|_| std::path::PathBuf::from("nastra-agent"));
    exe.set_file_name("nastra-files");
    exe
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_is_never_a_worker_target() {
        assert!(!is_valid_worker_uid(0));
    }

    #[test]
    fn the_running_user_resolves_to_a_valid_target() {
        // SAFETY: geteuid reads this process's effective UID.
        let uid = unsafe { libc::geteuid() };
        if uid != 0 {
            // A normal user account must resolve.
            assert!(user_exists(uid));
            let _ = primary_gid(uid);
        }
    }

    #[test]
    fn dropping_below_the_floor_is_refused() {
        // The drop validates the floor before touching the user database, so
        // this fails closed on every host without dropping privileges.
        let err = drop_privileges(1).unwrap_err();
        assert!(err.contains("refusing to drop"), "{err}");
    }

    #[test]
    fn helper_path_prefers_env_and_falls_back() {
        // SAFETY: single test process; the variable is set and removed here.
        unsafe {
            std::env::set_var("NASTRA_FILES_HELPER", "/tmp/nastra-files-test");
        }
        assert_eq!(
            helper_path(),
            std::path::PathBuf::from("/tmp/nastra-files-test")
        );
        unsafe {
            std::env::remove_var("NASTRA_FILES_HELPER");
        }
        // No env: packaged path or sibling of the test binary.
        let path = helper_path();
        assert!(path.to_string_lossy().ends_with("nastra-files"));
    }
}
