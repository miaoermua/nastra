//! `nastra-agent`: root-side privileged operations over a local Unix socket.
//!
//! Only the five whitelisted `AgentRequest` variants are accepted. Every
//! request produces one audit log line via `tracing`. The socket server is a
//! skeleton: peer-credential enforcement and zbus/systemd integration are
//! still to be added for Linux.

#[allow(dead_code)]
mod backend;
#[allow(dead_code)]
mod logfanout;

use backend::{is_valid_unit_name, BackendError, SystemdBackend, SystemdStubBackend, UnitOp};
use nastra_protocol::{AgentRequest, ApiError, ErrorCode};
use std::path::Path;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;
use tracing::{error, info, warn};

/// Result of authorizing the socket peer. On Linux, `SO_PEERCRED` must match
/// the configured web service UID; this is a stub until packaging defines it.
#[cfg(target_os = "linux")]
pub fn authorized_peer(_uid: u32, _expected_uid: u32) -> bool {
    false
}

#[cfg(not(target_os = "linux"))]
pub fn authorized_peer(_uid: u32, _expected_uid: u32) -> bool {
    false
}

/// Validate and dispatch one whitelisted agent request.
pub fn dispatch<B: SystemdBackend>(request: &AgentRequest, backend: &B) -> Result<(), ApiError> {
    let name = request.unit_name();
    if !is_valid_unit_name(name) {
        return Err(ApiError::new(
            ErrorCode::InvalidRequest,
            format!("invalid unit name: {name}"),
        ));
    }
    let op = match request {
        AgentRequest::StartUnit { .. } => UnitOp::Start,
        AgentRequest::StopUnit { .. } => UnitOp::Stop,
        AgentRequest::RestartUnit { .. } => UnitOp::Restart,
        AgentRequest::EnableUnit { .. } => UnitOp::Enable,
        AgentRequest::DisableUnit { .. } => UnitOp::Disable,
    };
    info!(
        op = request.op_name(),
        unit = name,
        "agent audit: authorized operation"
    );
    backend.apply(op, name).map_err(|e| match e {
        BackendError::ServiceNotFound(_) => ApiError::new(
            ErrorCode::ServiceNotFound,
            format!("service {name} not found"),
        ),
        BackendError::InvalidUnitName(_) => ApiError::new(
            ErrorCode::InvalidRequest,
            format!("invalid unit name: {name}"),
        ),
        BackendError::Unsupported(msg) => ApiError::new(ErrorCode::Unsupported, msg),
        BackendError::Failed(msg) => ApiError::new(ErrorCode::Internal, msg),
    })
}

async fn handle_connection<B: SystemdBackend>(stream: tokio::net::UnixStream, backend: Arc<B>) {
    let (read, mut write) = stream.into_split();
    let mut lines = BufReader::new(read).lines();
    loop {
        match lines.next_line().await {
            Ok(Some(line)) if line.trim().is_empty() => continue,
            Ok(Some(line)) => {
                let response: Result<(), ApiError> = match serde_json::from_str::<AgentRequest>(
                    &line,
                ) {
                    Ok(req) => dispatch(&req, backend.as_ref()),
                    Err(e) => {
                        warn!(error = %e, "agent audit: rejected malformed or non-whitelisted request");
                        Err(ApiError::new(
                            ErrorCode::InvalidRequest,
                            "unsupported or malformed agent operation",
                        ))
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

#[tokio::main]
async fn main() -> std::io::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "nastra_agent=info".into()),
        )
        .init();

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
    let backend = Arc::new(SystemdStubBackend);

    loop {
        match listener.accept().await {
            Ok((stream, _addr)) => {
                let backend = Arc::clone(&backend);
                tokio::spawn(async move {
                    handle_connection(stream, backend).await;
                });
            }
            Err(e) => error!(error = %e, "agent accept failed"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backend::MockBackend;

    #[test]
    fn dispatch_accepts_all_five_variants() {
        let backend = MockBackend::with_units(["ssh.service"]);
        for req in [
            AgentRequest::StartUnit {
                name: "ssh.service".into(),
            },
            AgentRequest::StopUnit {
                name: "ssh.service".into(),
            },
            AgentRequest::RestartUnit {
                name: "ssh.service".into(),
            },
            AgentRequest::EnableUnit {
                name: "ssh.service".into(),
            },
            AgentRequest::DisableUnit {
                name: "ssh.service".into(),
            },
        ] {
            assert!(dispatch(&req, &backend).is_ok());
        }
        assert_eq!(backend.applied.lock().unwrap().len(), 5);
    }

    #[test]
    fn dispatch_maps_missing_service_to_error_code() {
        let backend = MockBackend::with_units(Vec::<String>::new());
        let err = dispatch(
            &AgentRequest::RestartUnit {
                name: "missing.service".into(),
            },
            &backend,
        )
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::ServiceNotFound);
    }

    #[test]
    fn auth_stub_denies_all_peers_until_so_peercred_is_wired() {
        assert!(!authorized_peer(0, 0));
        assert!(!authorized_peer(1000, 1000));
    }
}
