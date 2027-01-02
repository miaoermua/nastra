//! PowerHost seam for the safe reboot/shutdown flow (`docs/api.md`
//! "安全重启与关机"). Injected into [`crate::state::AppState`] the same way
//! the mount and format hosts are: production uses [`SystemPowerHost`],
//! tests swap in a mock so nothing real is ever rebooted or shut down.
//!
//! The production host probes the host through `nastra-platform`
//! (`systemctl show` / `/proc` reads, read-only observation) and executes
//! through `nastra-agent` over its privileged Unix socket — the agent calls
//! logind (`Manager.Reboot` / `Manager.PowerOff`) in its own process, never
//! through a shell and never from this process. When the agent is
//! unreachable (development hosts), capability still reports from the probes
//! and execution fails with a recorded reason instead of pretending to work.
//!
//! Methods return boxed futures so the trait stays object-safe for the
//! `Arc<dyn PowerHost>` injection (async-fn-in-trait is not dyn-compatible).

use crate::agent_client::{AgentClient, CALL_TIMEOUT, MOUNT_TIMEOUT};
use nastra_platform::{
    RebootCapability, RebootChecklist, SystemRunner, reboot_capability, reboot_checklist,
};
use nastra_protocol::AgentRequest;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;

/// Root the probes read (`/` in production; `/proc` and the
/// `reboot-required` marker hang off it).
const PROBE_ROOT: &str = "/";

/// Object-safe future handle (async-fn-in-trait is not dyn-compatible).
pub type BoxedFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub trait PowerHost: Send + Sync {
    /// Capability probe: target units loaded, logind active, marker file.
    fn capability(&self) -> BoxedFuture<'_, RebootCapability>;
    /// Safety checklist snapshot (plan fingerprint material).
    fn checklist(&self) -> BoxedFuture<'_, RebootChecklist>;
    /// Unmount one temporary mount point before the power action.
    fn umount(&self, mountpoint: &str) -> BoxedFuture<'_, Result<(), String>>;
    /// Request a scheduled reboot through the agent.
    fn reboot(&self) -> BoxedFuture<'_, Result<(), String>>;
    /// Request a scheduled shutdown through the agent.
    fn power_off(&self) -> BoxedFuture<'_, Result<(), String>>;
}

/// Real host: platform probes over [`SystemRunner`], execution through the
/// agent socket (logind runs inside `nastra-agent`).
pub struct SystemPowerHost {
    client: AgentClient,
}

impl Default for SystemPowerHost {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemPowerHost {
    /// Build the host for the configured agent socket.
    pub fn new() -> Self {
        Self {
            client: AgentClient::from_env(),
        }
    }

    /// Run one privileged request through the agent on the blocking pool.
    async fn execute(
        &self,
        request: AgentRequest,
        timeout: std::time::Duration,
    ) -> Result<(), String> {
        let client = self.client.clone();
        tokio::task::spawn_blocking(move || {
            client
                .call(&request, timeout)
                .map(|_| ())
                .map_err(|e| e.message)
        })
        .await
        .map_err(|e| format!("agent call failed: {e}"))?
    }
}

impl PowerHost for SystemPowerHost {
    fn capability(&self) -> BoxedFuture<'_, RebootCapability> {
        Box::pin(async move {
            tokio::task::spawn_blocking(|| reboot_capability(&SystemRunner, Path::new(PROBE_ROOT)))
                .await
                .unwrap_or_default()
        })
    }

    fn checklist(&self) -> BoxedFuture<'_, RebootChecklist> {
        Box::pin(async move {
            tokio::task::spawn_blocking(|| reboot_checklist(&SystemRunner, Path::new(PROBE_ROOT)))
                .await
                .unwrap_or_default()
        })
    }

    fn umount(&self, mountpoint: &str) -> BoxedFuture<'_, Result<(), String>> {
        let request = AgentRequest::Unmount {
            mountpoint: mountpoint.to_string(),
            // Temporary mounts have no plan device to bind to; the agent
            // still refuses submounts and non-Nastra-managed points.
            device: None,
        };
        Box::pin(self.execute(request, MOUNT_TIMEOUT))
    }

    fn reboot(&self) -> BoxedFuture<'_, Result<(), String>> {
        Box::pin(self.execute(AgentRequest::Reboot, CALL_TIMEOUT))
    }

    fn power_off(&self) -> BoxedFuture<'_, Result<(), String>> {
        Box::pin(self.execute(AgentRequest::Shutdown, CALL_TIMEOUT))
    }
}
