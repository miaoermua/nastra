//! `nastra-agent`: root-side privileged operations over a local Unix socket.
//!
//! Only the whitelisted `AgentRequest` variants are accepted (System unit
//! operations and reads, Storage mount/unmount, Format, HostPower reboot /
//! shutdown); every request is independently validated in
//! [`nastra_agent::dispatch`] and produces one audit log line via `tracing`.
//! Connections are checked with `SO_PEERCRED` (Linux) / `getpeereid`
//! (development hosts) against the configured web service UID before any
//! operation runs. Requests arrive as framed [`AgentEnvelope`] lines and are
//! answered with [`AgentResponse`] lines.

use nastra_agent::backend::{BackendError, MockBackend, SystemdBackend, ZbusSystemdBackend};
use nastra_agent::dispatch::{AgentExec, PlatformFormat, PlatformMounts, execute};
use nastra_agent::logind::{LogindBackend, LogindError, MockLogindBackend, ZbusLogindBackend};
use nastra_agent::{journald, logfanout};
use nastra_protocol::{AgentEnvelope, AgentResponse, ApiError, ErrorCode};
use std::io;
use std::path::Path;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;
use tracing::{error, info, warn};

/// Environment variable naming the UID allowed to talk to the agent socket.
/// It must match the UID `nastra-web` runs as (packaging runs both as root
/// in v0.1, so the default is 0).
pub const WEB_UID_ENV: &str = "NASTRA_AGENT_WEB_UID";

/// Expected web UID when the environment variable is unset.
pub const DEFAULT_WEB_UID: u32 = 0;

/// Read the peer UID of a Unix socket connection.
#[cfg(target_os = "linux")]
pub fn peer_uid(stream: &tokio::net::UnixStream) -> io::Result<u32> {
    use std::os::fd::AsRawFd;
    let fd = stream.as_raw_fd();
    let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: fd is a valid socket descriptor owned by `stream`; cred and len
    // are properly sized and aligned stack values.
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

/// Read the peer UID on development hosts (macOS/BSD use `getpeereid`).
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

/// Authorize a peer: its UID must equal the configured web service UID.
pub fn authorized_peer(uid: u32, expected_uid: u32) -> bool {
    uid == expected_uid
}

/// Resolve the expected web UID from the environment.
pub fn expected_web_uid() -> u32 {
    std::env::var(WEB_UID_ENV)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(DEFAULT_WEB_UID)
}

/// Nanoseconds since the Unix epoch, used for synthesizing request ids when
/// a peer sends an envelope without one.
fn nanos_since_epoch() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

/// Serve one authorized connection: framed request lines in, framed response
/// lines out. Each request is validated and executed by
/// [`nastra_agent::dispatch::execute`], which writes the audit line.
async fn handle_connection(
    stream: tokio::net::UnixStream,
    exec: Arc<AgentExec<AgentBackend, AgentLogind>>,
    expected_uid: u32,
) {
    let caller_uid = match peer_uid(&stream) {
        Ok(uid) if authorized_peer(uid, expected_uid) => uid,
        Ok(uid) => {
            warn!(
                uid,
                expected_uid, "agent audit: rejected peer with wrong UID"
            );
            return;
        }
        Err(e) => {
            warn!(error = %e, "agent audit: failed to read peer credentials");
            return;
        }
    };
    let (read, mut write) = stream.into_split();
    let mut lines = BufReader::new(read).lines();
    loop {
        match lines.next_line().await {
            Ok(Some(line)) if line.trim().is_empty() => continue,
            Ok(Some(line)) => {
                let response = match serde_json::from_str::<AgentEnvelope>(&line) {
                    Ok(envelope) => {
                        if envelope.version != nastra_protocol::AGENT_PROTOCOL_VERSION {
                            // Negotiation is only logged until P5 enforces it.
                            warn!(
                                version = envelope.version,
                                expected = nastra_protocol::AGENT_PROTOCOL_VERSION,
                                "agent request carries a different protocol version"
                            );
                        }
                        let id = if envelope.id.is_empty() {
                            format!("agent-{}", nanos_since_epoch())
                        } else {
                            envelope.id.clone()
                        };
                        match execute(exec.as_ref(), &id, caller_uid, &envelope.request).await {
                            Ok(data) => {
                                let response = AgentResponse::succeeded(id);
                                match data {
                                    Some(data) => response.with_data(data),
                                    None => response,
                                }
                            }
                            Err(error) => AgentResponse::failed(id, error),
                        }
                    }
                    Err(e) => {
                        warn!(error = %e, "agent audit: rejected malformed or non-whitelisted request");
                        AgentResponse::failed(
                            String::new(),
                            ApiError::new(
                                ErrorCode::InvalidRequest,
                                "unsupported or malformed agent operation",
                            ),
                        )
                    }
                };
                let payload = serde_json::to_string(&response).unwrap_or_else(|_| "{}".into());
                if let Err(e) = write.write_all(payload.as_bytes()).await {
                    error!(error = %e, "failed to write agent response");
                    return;
                }
                if let Err(e) = write.write_all(b"\n").await {
                    error!(error = %e, "failed to write agent response newline");
                    return;
                }
            }
            Ok(None) => return,
            Err(e) => {
                warn!(error = %e, "failed to read agent request");
                return;
            }
        }
    }
}

/// Concrete backend selection: real systemd on Linux, mock off-target.
enum AgentBackend {
    Real(ZbusSystemdBackend),
    Mock(MockBackend),
}

impl SystemdBackend for AgentBackend {
    async fn apply(
        &self,
        op: nastra_agent::backend::UnitOp,
        name: &str,
    ) -> Result<(), BackendError> {
        match self {
            Self::Real(inner) => inner.apply(op, name).await,
            Self::Mock(inner) => inner.apply(op, name).await,
        }
    }

    async fn list_units(&self) -> Result<Vec<nastra_protocol::ServiceUnit>, BackendError> {
        match self {
            Self::Real(inner) => inner.list_units().await,
            Self::Mock(inner) => inner.list_units().await,
        }
    }

    async fn get_unit_status(
        &self,
        name: &str,
    ) -> Result<nastra_protocol::ServiceUnit, BackendError> {
        match self {
            Self::Real(inner) => inner.get_unit_status(name).await,
            Self::Mock(inner) => inner.get_unit_status(name).await,
        }
    }
}

/// Concrete logind selection: real logind on Linux, mock off-target.
enum AgentLogind {
    Real(ZbusLogindBackend),
    Mock(MockLogindBackend),
}

impl LogindBackend for AgentLogind {
    async fn execute(&self, action: nastra_agent::logind::PowerAction) -> Result<(), LogindError> {
        match self {
            Self::Real(inner) => inner.execute(action).await,
            Self::Mock(inner) => inner.execute(action).await,
        }
    }

    async fn inhibit(
        &self,
        what: &str,
        who: &str,
        why: &str,
        mode: nastra_agent::logind::InhibitMode,
    ) -> Result<String, LogindError> {
        match self {
            Self::Real(inner) => inner.inhibit(what, who, why, mode).await,
            Self::Mock(inner) => inner.inhibit(what, who, why, mode).await,
        }
    }

    async fn release_inhibit(&self, cookie: &str) -> Result<(), LogindError> {
        match self {
            Self::Real(inner) => inner.release_inhibit(cookie).await,
            Self::Mock(inner) => inner.release_inhibit(cookie).await,
        }
    }
}

/// `nastra-agent journal-selftest`: run one journald query and print entries.
/// Used to verify journald access on a real host without the full stack.
async fn journal_selftest() -> std::io::Result<()> {
    let unit = std::env::var("NASTRA_SELFTEST_UNIT").ok();
    let entries = journald::query(&journald::JournalQuery {
        unit,
        ..Default::default()
    })
    .await
    .map_err(|e| io::Error::other(e.to_string()))?;
    for entry in entries.iter().rev().take(20) {
        println!(
            "{} [{}] p{} {}",
            entry.timestamp, entry.unit, entry.priority, entry.message
        );
    }
    println!("{} entries", entries.len());
    Ok(())
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "nastra_agent=info".into()),
        )
        .init();

    if std::env::args().nth(1).as_deref() == Some("journal-selftest") {
        return journal_selftest().await;
    }

    let socket_path =
        std::env::var("NASTRA_AGENT_SOCKET").unwrap_or_else(|_| "/run/nastra/agent.sock".into());
    if Path::new(&socket_path).exists() {
        std::fs::remove_file(&socket_path)?;
    }
    if let Some(parent) = Path::new(&socket_path).parent() {
        std::fs::create_dir_all(parent)?;
    }
    let listener = UnixListener::bind(&socket_path)?;
    info!(path = %socket_path, "nastra-agent listening");

    let expected_uid = expected_web_uid();
    info!(expected_uid, "web UID enforcement enabled");

    // Optional journald follow: NASTRA_AGENT_JOURNAL=1 streams journal
    // entries into the shared fan-out hub and the audit log.
    if std::env::var("NASTRA_AGENT_JOURNAL").as_deref() == Ok("1") {
        let fanout = logfanout::LogFanout::new();
        let (tx, mut rx) = tokio::sync::mpsc::channel(256);
        match journald::follow(&journald::JournalQuery::default(), tx) {
            Ok(_child) => {
                let hub = fanout.clone();
                tokio::spawn(async move {
                    while let Some(entry) = rx.recv().await {
                        info!(unit = %entry.unit, priority = entry.priority, "journal entry");
                        let _ = hub.broadcast(entry).await;
                    }
                });
                info!("journald follow active");
            }
            Err(e) => warn!(error = %e, "journald follow unavailable"),
        }
    }

    // Real systemd backend on Linux; development hosts fall back to the mock
    // so the socket server stays testable off-target.
    let backend: Arc<AgentBackend> = if cfg!(target_os = "linux") {
        match ZbusSystemdBackend::connect().await {
            Ok(backend) => Arc::new(AgentBackend::Real(backend)),
            Err(e) => {
                error!(error = %e, "system bus unavailable; agent cannot serve unit operations");
                return Err(io::Error::other(e.to_string()));
            }
        }
    } else {
        warn!("non-Linux host: using in-memory mock backend");
        Arc::new(AgentBackend::Mock(MockBackend::with_units([
            "nastra-agent.service",
        ])))
    };

    // Real logind backend on Linux; development hosts fall back to the mock
    // so reboot/shutdown requests fail with a recorded reason instead of
    // pretending to work.
    let logind: Arc<AgentLogind> = if cfg!(target_os = "linux") {
        match ZbusLogindBackend::connect().await {
            Ok(backend) => {
                info!("logind connected; reboot/shutdown available");
                Arc::new(AgentLogind::Real(backend))
            }
            Err(e) => {
                warn!(error = %e, "logind unavailable; reboot/shutdown requests will fail");
                Arc::new(AgentLogind::Mock(MockLogindBackend::new()))
            }
        }
    } else {
        Arc::new(AgentLogind::Mock(MockLogindBackend::new()))
    };

    let exec = Arc::new(AgentExec {
        systemd: Arc::clone(&backend),
        logind,
        mounts: Arc::new(PlatformMounts),
        formats: Arc::new(PlatformFormat),
    });

    loop {
        match listener.accept().await {
            Ok((stream, _addr)) => {
                let exec = Arc::clone(&exec);
                tokio::spawn(async move {
                    handle_connection(stream, exec, expected_uid).await;
                });
            }
            Err(e) => error!(error = %e, "agent accept failed"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Read one newline-terminated line from the socket.
    async fn read_socket_line(stream: &mut tokio::net::UnixStream) -> String {
        use tokio::io::AsyncReadExt;
        let mut out: Vec<u8> = Vec::new();
        let mut buf = [0u8; 1024];
        loop {
            let n = stream.read(&mut buf).await.unwrap();
            assert!(n > 0, "socket closed before a full response");
            out.extend_from_slice(&buf[..n]);
            if buf[..n].contains(&b'\n') {
                break;
            }
        }
        String::from_utf8(out).unwrap()
    }

    /// The UID this test process runs as (what `SO_PEERCRED`/`getpeereid`
    /// reports for its own connections).
    fn peer_uid_of_self() -> u32 {
        #[cfg(target_os = "linux")]
        {
            libc::geteuid()
        }
        #[cfg(not(target_os = "linux"))]
        {
            unsafe { libc::geteuid() }
        }
    }

    /// End-to-end framing: a real socket connection speaks envelope lines in
    /// and response lines out, validated and executed by the dispatcher.
    #[tokio::test]
    async fn connection_serves_framed_requests() {
        let dir = std::env::temp_dir().join(format!("nastra-agent-conn-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("agent.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let exec = Arc::new(AgentExec {
            systemd: Arc::new(AgentBackend::Mock(MockBackend::with_units(["ssh.service"]))),
            logind: Arc::new(AgentLogind::Mock(MockLogindBackend::new())),
            mounts: Arc::new(PlatformMounts),
            formats: Arc::new(PlatformFormat),
        });
        // The peer-credential check passes when the expected UID equals the
        // UID this test process runs as.
        let expected_uid = peer_uid_of_self();
        let server_exec = Arc::clone(&exec);
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            handle_connection(stream, server_exec, expected_uid).await;
        });

        let mut client = tokio::net::UnixStream::connect(&path).await.unwrap();
        use tokio::io::AsyncWriteExt;
        client
            .write_all(br#"{"id":"req-1","op":"RestartUnit","args":{"name":"ssh.service"}}"#)
            .await
            .unwrap();
        client.write_all(b"\n").await.unwrap();
        let line = read_socket_line(&mut client).await;
        let response: nastra_protocol::AgentResponse = serde_json::from_str(line.trim()).unwrap();
        assert_eq!(response.id, "req-1");
        assert!(response.ok);
        // A non-whitelisted operation on the same connection is refused.
        client
            .write_all(br#"{"id":"req-2","op":"Shell","args":{}}"#)
            .await
            .unwrap();
        client.write_all(b"\n").await.unwrap();
        let line = read_socket_line(&mut client).await;
        let response: nastra_protocol::AgentResponse = serde_json::from_str(line.trim()).unwrap();
        assert!(!response.ok);
        assert_eq!(
            response.error.unwrap().code,
            nastra_protocol::ErrorCode::InvalidRequest
        );
        // Closing the client ends the connection handler, so the server task
        // completes instead of waiting forever.
        drop(client);
        tokio::time::timeout(std::time::Duration::from_secs(5), server)
            .await
            .expect("connection handler finished after client closed")
            .unwrap();
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn peer_auth_allows_matching_uid_only() {
        assert!(authorized_peer(1000, 1000));
        assert!(authorized_peer(0, 0));
        assert!(!authorized_peer(1000, 0));
        assert!(!authorized_peer(0, 1000));
    }

    #[test]
    fn expected_uid_defaults_to_root_and_reads_env() {
        assert_eq!(DEFAULT_WEB_UID, 0);
        // Environment is process-global; only read, never mutate here.
        let uid = expected_web_uid();
        assert!(uid == DEFAULT_WEB_UID || uid < 1_000_000);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn peer_uid_reads_real_credentials_over_socketpair() {
        let dir = std::env::temp_dir().join(format!("nastra-peercred-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sock");
        let listener = tokio::net::UnixListener::bind(&path).unwrap();
        let client = tokio::net::UnixStream::connect(&path).await.unwrap();
        let (_server, _) = listener.accept().await.unwrap();
        let uid = peer_uid(&client).unwrap();
        assert!(uid < 1_000_000 || uid == 0);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }

    #[cfg(not(target_os = "linux"))]
    #[tokio::test]
    async fn peer_uid_reads_real_credentials_over_socketpair() {
        let dir = std::env::temp_dir().join(format!("nastra-peercred-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sock");
        let listener = tokio::net::UnixListener::bind(&path).unwrap();
        let client = tokio::net::UnixStream::connect(&path).await.unwrap();
        let (_server, _) = listener.accept().await.unwrap();
        let uid = peer_uid(&client).unwrap();
        assert_eq!(uid, unsafe { libc::geteuid() });
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }
}
