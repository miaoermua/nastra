//! Local-UID authentication for Unix-socket connections.
//!
//! When `nastra-web` talks to a local Unix socket (for example the agent
//! socket on the same host), the peer's credentials are read with
//! `SO_PEERCRED` (Linux) or `getpeereid` (development hosts) and compared
//! against `users.linux_uid` in the database. Non-Unix connections keep the
//! existing cookie/token flow; this module only adds the local-UID path.

use nastra_core::db::{Db, DbError, StoredUser};
use std::io;

/// Read the peer UID of a connected Unix socket.
#[cfg(target_os = "linux")]
pub fn peer_uid(stream: &tokio::net::UnixStream) -> io::Result<u32> {
    use std::os::fd::AsRawFd;
    let fd = stream.as_raw_fd();
    let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: fd is a valid connected socket descriptor owned by `stream`.
    let rc = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            &mut cred as *mut libc::ucred as *mut libc::c_void,
            &mut len,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(cred.uid)
}

/// Read the peer UID on development hosts (macOS/BSD).
#[cfg(not(target_os = "linux"))]
pub fn peer_uid(stream: &tokio::net::UnixStream) -> io::Result<u32> {
    use std::os::fd::AsRawFd;
    let fd = stream.as_raw_fd();
    let mut uid: libc::uid_t = 0;
    let mut gid: libc::gid_t = 0;
    // SAFETY: fd is a valid connected socket descriptor owned by `stream`.
    let rc = unsafe { libc::getpeereid(fd, &mut uid, &mut gid) };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(uid)
}

/// Pure UID mapping check: allow when any account carries this `linux_uid`.
/// Keeping it free of libc and DB handles makes the mapping unit-testable.
pub fn uid_allowed(uid: u32, mapped_uids: &[Option<u32>]) -> bool {
    mapped_uids.iter().any(|mapped| *mapped == Some(uid))
}

/// Collect the `linux_uid` values of every account.
pub fn mapped_uids(users: &[StoredUser]) -> Vec<Option<u32>> {
    users.iter().map(|u| u.linux_uid).collect()
}

/// Authorize a local UID against the account database. Returns the matching
/// account when one carries exactly this `linux_uid`.
pub async fn authorize_local_uid(db: &Db, uid: u32) -> Result<Option<StoredUser>, DbError> {
    let users = db.list_users().await?;
    Ok(users
        .into_iter()
        .find(|u| u.linux_uid == Some(uid)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uid_mapping_allows_only_mapped_uids() {
        // Mocked credential table: uid 0 (root) and uid 1000 (miaoer).
        let mapped = vec![Some(0u32), None, Some(1000)];
        assert!(uid_allowed(0, &mapped));
        assert!(uid_allowed(1000, &mapped));
        assert!(!uid_allowed(999, &mapped));
        // Empty table denies everyone.
        assert!(!uid_allowed(0, &[]));
    }

    #[test]
    fn mapped_uids_extracts_linux_uid_column() {
        let users = vec![StoredUser {
            username: "miaoer".into(),
            password_hash: "x".into(),
            role: nastra_core::db::Role::Admin,
            linux_user: Some("miaoer".into()),
            linux_uid: Some(1000),
            totp_secret: None,
            created_at: 0,
        }];
        assert_eq!(mapped_uids(&users), vec![Some(1000)]);
    }

    #[tokio::test]
    async fn peer_uid_matches_current_uid_over_real_socket() {
        let dir = std::env::temp_dir().join(format!("nastra-web-auth-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sock");
        let listener = tokio::net::UnixListener::bind(&path).unwrap();
        let client = tokio::net::UnixStream::connect(&path).await.unwrap();
        let (_server, _) = listener.accept().await.unwrap();
        let uid = peer_uid(&client).unwrap();
        #[cfg(target_os = "linux")]
        assert!(uid == unsafe { libc::geteuid() } || uid == 0);
        #[cfg(not(target_os = "linux"))]
        assert_eq!(uid, unsafe { libc::geteuid() });
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }
}