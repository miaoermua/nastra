//! PowerHost seam for the safe reboot/shutdown flow (`docs/api.md`
//! "安全重启与关机"). Injected into [`crate::state::AppState`] the same way
//! the mount and format hosts are: production uses [`SystemPowerHost`],
//! tests swap in a mock so nothing real is ever rebooted or shut down.
//!
//! The production host probes the host through `nastra-platform`
//! (`systemctl show` / `/proc` reads) and executes through logind over
//! D-Bus (`nastra_agent::logind::ZbusLogindBackend`) — never through a
//! shell. Off-target hosts (no system bus) keep the probes but have no
//! logind connection, so capability reports `unmanaged` and execution
//! fails with a recorded reason instead of pretending to work.
//!
//! Methods return boxed futures so the trait stays object-safe for the
//! `Arc<dyn PowerHost>` injection (async-fn-in-trait is not dyn-compatible).

use nastra_agent::logind::{LogindBackend, PowerAction, ZbusLogindBackend};
use nastra_platform::{
    RebootCapability, RebootChecklist, SystemRunner, reboot_capability, reboot_checklist, umount_at,
};
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;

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
    /// Request a scheduled reboot through logind.
    fn reboot(&self) -> BoxedFuture<'_, Result<(), String>>;
    /// Request a scheduled shutdown through logind.
    fn power_off(&self) -> BoxedFuture<'_, Result<(), String>>;
}

/// Real host: platform probes over [`SystemRunner`], execution through the
/// logind D-Bus backend when the system bus is reachable.
pub struct SystemPowerHost {
    logind: Option<Arc<ZbusLogindBackend>>,
}

impl SystemPowerHost {
    /// Build the host, connecting to logind on Linux; off-target hosts get
    /// no connection (probes still work, execution reports unavailable).
    pub async fn new() -> Self {
        #[cfg(target_os = "linux")]
        match ZbusLogindBackend::connect().await {
            Ok(backend) => {
                return Self {
                    logind: Some(Arc::new(backend)),
                };
            }
            Err(e) => {
                tracing::warn!(error = %e, "logind unavailable; reboot/shutdown unmanaged");
            }
        }
        Self { logind: None }
    }

    /// Run one power action through logind when the bus is reachable.
    async fn execute(&self, action: PowerAction) -> Result<(), String> {
        match &self.logind {
            Some(backend) => backend.execute(action).await.map_err(|e| e.to_string()),
            None => Err("logind is not available on this host".to_string()),
        }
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
        let mountpoint = mountpoint.to_string();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || umount_at(&SystemRunner, &mountpoint))
                .await
                .map_err(|e| format!("umount task failed: {e}"))?
        })
    }

    fn reboot(&self) -> BoxedFuture<'_, Result<(), String>> {
        Box::pin(self.execute(PowerAction::Reboot))
    }

    fn power_off(&self) -> BoxedFuture<'_, Result<(), String>> {
        Box::pin(self.execute(PowerAction::PowerOff))
    }
}
