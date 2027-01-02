//! Minimal client for the `nastra-agent` privileged Unix socket.
//!
//! Every privileged operation the web layer performs (unit start/stop,
//! mount/unmount, format, reboot, shutdown) is sent to the agent as a framed
//! [`AgentEnvelope`] and answered with an [`AgentResponse`]; the agent
//! validates and executes it in its own process. This client deliberately
//! links no D-Bus backend: `nastra-web` only depends on the protocol types.
//!
//! Calls are blocking (one short-lived connection per request, bounded by a
//! read timeout); the mount/format host seams run them on the blocking pool
//! via `spawn_blocking`, and the power host does the same.

use nastra_platform::{FormatHost, MountHost, SystemFormatHost, SystemMountHost};
use nastra_protocol::{
    AGENT_PROTOCOL_VERSION, AgentEnvelope, AgentRequest, AgentResponse, ApiError, DeviceFingerprint,
    ErrorCode, ServiceUnit,
};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Environment variable naming the agent socket path.
pub const AGENT_SOCKET_ENV: &str = "NASTRA_AGENT_SOCKET";
/// Default agent socket path (matches `nastra-agent` and the deb packaging).
pub const DEFAULT_AGENT_SOCKET: &str = "/run/nastra/agent.sock";

/// Timeout for ordinary requests (unit ops, reads, power actions).
pub const CALL_TIMEOUT: Duration = Duration::from_secs(15);
/// Mounts can take a while (spun-up USB, network filesystems); the agent
/// bounds the command itself at 30s.
pub const MOUNT_TIMEOUT: Duration = Duration::from_secs(45);
/// Format runs wipefs + mkfs, each bounded at 120s inside the agent.
pub const FORMAT_TIMEOUT: Duration = Duration::from_secs(300);

/// Whitelisted systemd unit operations (mirrors the protocol variants).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnitOp {
    Start,
    Stop,
    Restart,
    Enable,
    Disable,
}

impl UnitOp {
    /// The protocol request for this operation on one unit.
    pub fn request(self, name: &str) -> AgentRequest {
        match self {
            Self::Start => AgentRequest::StartUnit { name: name.into() },
            Self::Stop => AgentRequest::StopUnit { name: name.into() },
            Self::Restart => AgentRequest::RestartUnit { name: name.into() },
            Self::Enable => AgentRequest::EnableUnit { name: name.into() },
            Self::Disable => AgentRequest::DisableUnit { name: name.into() },
        }
    }
}

/// Resolve the agent socket path from the environment.
pub fn socket_path() -> PathBuf {
    std::env::var_os(AGENT_SOCKET_ENV)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_AGENT_SOCKET))
}

/// Blocking Unix-socket client for the agent IPC.
#[derive(Debug, Clone)]
pub struct AgentClient {
    path: PathBuf,
}

impl AgentClient {
    /// Build the client for the configured socket path.
    pub fn from_env() -> Self {
        Self::new(socket_path())
    }

    /// Build the client for an explicit socket path.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// The socket path this client talks to.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Send one request and return the response payload (read-only ops) or
    /// the structured error the agent reported.
    pub fn call(
        &self,
        request: &AgentRequest,
        timeout: Duration,
    ) -> Result<Option<serde_json::Value>, ApiError> {
        let mut stream = std::os::unix::net::UnixStream::connect(&self.path).map_err(|e| {
            ApiError::new(
                ErrorCode::Unsupported,
                format!(
                    "nastra-agent is not reachable at {}: {e}",
                    self.path.display()
                ),
            )
        })?;
        stream
            .set_read_timeout(Some(timeout))
            .map_err(|e| ApiError::new(ErrorCode::Internal, format!("socket timeout: {e}")))?;
        stream
            .set_write_timeout(Some(timeout))
            .map_err(|e| ApiError::new(ErrorCode::Internal, format!("socket timeout: {e}")))?;
        use std::io::{BufRead, BufReader, Write};
        let envelope = AgentEnvelope {
            id: uuid::Uuid::new_v4().to_string(),
            version: AGENT_PROTOCOL_VERSION,
            request: request.clone(),
        };
        let mut line =
            serde_json::to_string(&envelope).map_err(|e| internal(format!("encode: {e}")))?;
        line.push('\n');
        stream
            .write_all(line.as_bytes())
            .map_err(|e| internal(format!("write to agent: {e}")))?;
        stream.flush().ok();
        let mut response_line = String::new();
        BufReader::new(&stream)
            .read_line(&mut response_line)
            .map_err(|e| internal(format!("read agent response: {e}")))?;
        let response: AgentResponse = serde_json::from_str(response_line.trim())
            .map_err(|e| internal(format!("malformed agent response: {e}")))?;
        if response.ok {
            Ok(response.data)
        } else {
            Err(response.error.unwrap_or_else(|| {
                ApiError::new(ErrorCode::Internal, "agent reported failure without detail")
            }))
        }
    }

    /// List all units through the agent (read-only).
    pub fn list_units(&self) -> Result<Vec<ServiceUnit>, ApiError> {
        let data = self
            .call(&AgentRequest::ListUnits, CALL_TIMEOUT)?
            .ok_or_else(|| ApiError::new(ErrorCode::Internal, "agent returned no unit list"))?;
        serde_json::from_value(data).map_err(|e| internal(format!("unit list decode: {e}")))
    }

    /// Read one unit through the agent (read-only).
    pub fn get_unit(&self, name: &str) -> Result<ServiceUnit, ApiError> {
        let data = self
            .call(&AgentRequest::GetUnit { name: name.into() }, CALL_TIMEOUT)?
            .ok_or_else(|| ApiError::new(ErrorCode::Internal, "agent returned no unit status"))?;
        serde_json::from_value(data).map_err(|e| internal(format!("unit decode: {e}")))
    }

    /// Apply one whitelisted unit operation.
    pub fn unit_op(&self, op: UnitOp, name: &str) -> Result<(), ApiError> {
        self.call(&op.request(name), CALL_TIMEOUT).map(|_| ())
    }

    /// Mount a device at a mount point.
    pub fn mount(
        &self,
        device: &str,
        mountpoint: &str,
        fstype: &str,
        options: &[String],
    ) -> Result<(), ApiError> {
        self.call(
            &AgentRequest::Mount {
                device: device.into(),
                mountpoint: mountpoint.into(),
                fstype: fstype.into(),
                options: options.to_vec(),
            },
            MOUNT_TIMEOUT,
        )
        .map(|_| ())
    }

    /// Unmount one mount point, binding the operation to the device the
    /// mount is expected to correspond to. The agent refuses a mount point
    /// that now carries a different device, has submounts, or is not a
    /// Nastra-managed mount.
    pub fn unmount(
        &self,
        mountpoint: &str,
        expected_device: Option<&str>,
    ) -> Result<(), ApiError> {
        self.call(
            &AgentRequest::Unmount {
                mountpoint: mountpoint.into(),
                device: expected_device.map(str::to_string),
            },
            MOUNT_TIMEOUT,
        )
        .map(|_| ())
    }

    /// Format a device (destructive). `fingerprint` carries the device
    /// identity captured at plan time; the agent re-verifies it independently.
    pub fn format(
        &self,
        device: &str,
        fstype: &str,
        label: Option<&str>,
        fingerprint: Option<&DeviceFingerprint>,
    ) -> Result<(), ApiError> {
        self.call(
            &AgentRequest::Format {
                device: device.into(),
                fstype: fstype.into(),
                label: label.map(str::to_string),
                fingerprint: fingerprint.cloned(),
            },
            FORMAT_TIMEOUT,
        )
        .map(|_| ())
    }

    /// Request a scheduled reboot through the agent.
    pub fn reboot(&self) -> Result<(), ApiError> {
        self.call(&AgentRequest::Reboot, CALL_TIMEOUT).map(|_| ())
    }

    /// Request a scheduled shutdown through the agent.
    pub fn shutdown(&self) -> Result<(), ApiError> {
        self.call(&AgentRequest::Shutdown, CALL_TIMEOUT).map(|_| ())
    }

    /// Read-only capability probe: which privileged operations the agent can
    /// perform. Web asks this instead of reading its own (unprivileged)
    /// process capabilities.
    pub fn capabilities(&self) -> Result<serde_json::Value, ApiError> {
        self.call(&AgentRequest::Capabilities, CALL_TIMEOUT)
            .map(|data| data.unwrap_or_default())
    }

    /// Apply CPU frequency scaling settings through the agent (B8).
    pub fn apply_cpu_power(
        &self,
        governor: Option<&str>,
        min_freq_khz: Option<u64>,
        max_freq_khz: Option<u64>,
        energy_performance_preference: Option<&str>,
        boost: Option<bool>,
    ) -> Result<(), ApiError> {
        self.call(
            &AgentRequest::ApplyCpuPower {
                governor: governor.map(str::to_string),
                min_freq_khz,
                max_freq_khz,
                energy_performance_preference: energy_performance_preference.map(str::to_string),
                boost,
            },
            CALL_TIMEOUT,
        )
        .map(|_| ())
    }

    /// Update the disk-standby watcher policy through the agent (B9). The
    /// agent persists it and adjusts its watcher accordingly.
    pub fn set_disk_sleep(&self, enabled: bool, idle_minutes: u32) -> Result<(), ApiError> {
        self.call(
            &AgentRequest::SetDiskSleep {
                enabled,
                idle_minutes,
            },
            CALL_TIMEOUT,
        )
        .map(|_| ())
    }

    /// Put one rotational disk into standby immediately through the agent.
    pub fn sleep_disk(&self, device: &str) -> Result<(), ApiError> {
        self.call(
            &AgentRequest::SleepDisk {
                device: device.to_string(),
            },
            CALL_TIMEOUT,
        )
        .map(|_| ())
    }

    /// Launch a controlled `nastra-files` worker through the agent. The
    /// target UID is a hint the agent verifies against its own user database;
    /// paths are checked against the agent's allowed-dirs configuration.
    pub fn run_file_worker(
        &self,
        source: &str,
        target: &str,
        mode: &str,
        conflict: &str,
        run_as_uid: u32,
    ) -> Result<(), ApiError> {
        self.call(
            &AgentRequest::RunFileWorker {
                source: source.to_string(),
                target: target.to_string(),
                mode: mode.to_string(),
                conflict: conflict.to_string(),
                run_as_uid: Some(run_as_uid),
            },
            // Worker duration is not bounded by CALL_TIMEOUT; the agent waits
            // for the worker, so the caller gets a generous window.
            std::time::Duration::from_secs(3600),
        )
        .map(|_| ())
    }
}

fn internal(message: String) -> ApiError {
    ApiError::new(ErrorCode::Internal, message)
}

// --- Host seams backed by the agent ---------------------------------------

/// Mount host whose privileged half runs in `nastra-agent`; the observation
/// half (device inspection, mount-point state) stays in-process because it
/// is read-only.
#[derive(Debug, Clone)]
pub struct AgentMountHost {
    client: AgentClient,
    local: SystemMountHost,
}

impl Default for AgentMountHost {
    fn default() -> Self {
        Self::new()
    }
}

impl AgentMountHost {
    /// Build the host for the configured agent socket.
    pub fn new() -> Self {
        Self {
            client: AgentClient::from_env(),
            local: SystemMountHost,
        }
    }
}

impl MountHost for AgentMountHost {
    fn inspect_device(&self, device: &str) -> Result<Option<nastra_platform::MountDevice>, String> {
        self.local.inspect_device(device)
    }

    fn mounted_at(
        &self,
        mountpoint: &str,
    ) -> Result<Option<nastra_platform::FilesystemInfo>, String> {
        self.local.mounted_at(mountpoint)
    }

    fn privileged(&self) -> bool {
        // The agent owns privileged execution: ask it what it can do rather
        // than reading the web process's own (unprivileged) capabilities.
        // When the agent is unreachable the answer is no — fail closed.
        self.client
            .capabilities()
            .ok()
            .and_then(|data| data.get("mount").and_then(serde_json::Value::as_bool))
            .unwrap_or(false)
    }

    fn dir_state(&self, path: &str) -> nastra_platform::DirState {
        self.local.dir_state(path)
    }

    fn create_dir(&self, path: &str) -> Result<(), String> {
        self.local.create_dir(path)
    }

    fn remove_dir(&self, path: &str) -> Result<(), String> {
        self.local.remove_dir(path)
    }

    fn mount(
        &self,
        device: &str,
        mountpoint: &str,
        fstype: &str,
        options: &[String],
    ) -> Result<(), String> {
        self.client
            .mount(device, mountpoint, fstype, options)
            .map_err(|e| e.message)
    }

    fn umount(&self, mountpoint: &str, expected_device: Option<&str>) -> Result<(), String> {
        self.client
            .unmount(mountpoint, expected_device)
            .map_err(|e| e.message)
    }
}

/// Format host whose destructive half runs in `nastra-agent`; identity,
/// power-state and capability probes stay in-process (read-only).
#[derive(Debug, Clone)]
pub struct AgentFormatHost {
    client: AgentClient,
    local: SystemFormatHost,
}

impl Default for AgentFormatHost {
    fn default() -> Self {
        Self::new()
    }
}

impl AgentFormatHost {
    /// Build the host for the configured agent socket.
    pub fn new() -> Self {
        Self {
            client: AgentClient::from_env(),
            local: SystemFormatHost,
        }
    }
}

impl FormatHost for AgentFormatHost {
    fn identity(&self, device: &str) -> Result<Option<nastra_platform::DeviceIdentity>, String> {
        self.local.identity(device)
    }

    fn power_state(&self, device: &str) -> nastra_platform::DiskPowerState {
        self.local.power_state(device)
    }

    fn root_source(&self) -> Option<String> {
        self.local.root_source()
    }

    fn privileged(&self) -> bool {
        // Same as [`AgentMountHost::privileged`]: ask the agent, fail closed
        // when it is unreachable.
        self.client
            .capabilities()
            .ok()
            .and_then(|data| data.get("format").and_then(serde_json::Value::as_bool))
            .unwrap_or(false)
    }

    fn supported_types(&self) -> Vec<String> {
        self.local.supported_types()
    }

    fn format(
        &self,
        device: &str,
        fstype: &str,
        label: Option<&str>,
        fingerprint: Option<&DeviceFingerprint>,
    ) -> Result<(), String> {
        self.client
            .format(device, fstype, label, fingerprint)
            .map_err(|e| e.message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::sync::mpsc;

    static SOCKET_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    /// Fake agent: serves one connection per response (the client connects
    /// per call), answering each request line with the matching response and
    /// reporting every envelope it received.
    fn fake_agent(responses: Vec<AgentResponse>) -> (PathBuf, mpsc::Receiver<AgentEnvelope>) {
        // Parallel tests must not share a socket path.
        let seq = SOCKET_SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("nastra-agent-client-{}-{seq}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("agent.sock");
        let _ = std::fs::remove_file(&path);
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for response in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                let envelope: AgentEnvelope = serde_json::from_str(line.trim()).unwrap();
                tx.send(envelope).unwrap();
                let mut out = serde_json::to_string(&response).unwrap();
                out.push('\n');
                stream.write_all(out.as_bytes()).unwrap();
            }
        });
        (path, rx)
    }

    fn cleanup(path: &Path) {
        let _ = std::fs::remove_file(path);
        if let Some(parent) = path.parent() {
            let _ = std::fs::remove_dir(parent);
        }
    }

    #[test]
    fn power_requests_round_trip_through_the_socket() {
        let (path, rx) = fake_agent(vec![
            AgentResponse::succeeded("ignored"),
            AgentResponse::succeeded("ignored"),
        ]);
        let client = AgentClient::new(&path);
        client.reboot().unwrap();
        client.shutdown().unwrap();
        let first = rx.recv().unwrap();
        assert_eq!(first.request, AgentRequest::Reboot);
        assert_eq!(first.version, AGENT_PROTOCOL_VERSION);
        assert!(!first.id.is_empty());
        let second = rx.recv().unwrap();
        assert_eq!(second.request, AgentRequest::Shutdown);
        cleanup(&path);
    }

    #[test]
    fn unit_operations_map_to_whitelisted_variants() {
        let (path, rx) = fake_agent(vec![AgentResponse::succeeded("ignored")]);
        let client = AgentClient::new(&path);
        client.unit_op(UnitOp::Restart, "ssh.service").unwrap();
        let envelope = rx.recv().unwrap();
        assert_eq!(
            envelope.request,
            AgentRequest::RestartUnit {
                name: "ssh.service".into()
            }
        );
        cleanup(&path);
    }

    #[test]
    fn read_payloads_are_decoded() {
        let unit = ServiceUnit {
            name: "ssh.service".into(),
            description: String::new(),
            active_state: "active".into(),
            sub_state: "running".into(),
            load_state: "loaded".into(),
            enabled: true,
        };
        let response =
            AgentResponse::succeeded("ignored").with_data(serde_json::to_value(&unit).unwrap());
        let (path, _rx) = fake_agent(vec![response]);
        let client = AgentClient::new(&path);
        let decoded = client.get_unit("ssh.service").unwrap();
        assert_eq!(decoded.name, "ssh.service");
        cleanup(&path);
    }

    #[test]
    fn structured_errors_propagate_with_their_codes() {
        let error = ApiError::new(ErrorCode::FileNotFound, "device does not exist");
        let (path, _rx) = fake_agent(vec![AgentResponse::failed("ignored", error)]);
        let client = AgentClient::new(&path);
        let err = client
            .mount("/dev/sdb1", "/mnt/data", "ext4", &[])
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::FileNotFound);
        assert_eq!(err.message, "device does not exist");
        cleanup(&path);
    }

    #[test]
    fn unreachable_agent_is_unsupported_not_internal() {
        let dir =
            std::env::temp_dir().join(format!("nastra-agent-client-dead-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("missing.sock");
        let client = AgentClient::new(&path);
        let err = client.reboot().unwrap_err();
        assert_eq!(err.code, ErrorCode::Unsupported);
        let _ = std::fs::remove_dir(&dir);
    }
}
