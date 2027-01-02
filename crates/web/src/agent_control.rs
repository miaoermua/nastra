//! Agent control seam for host operations without a dedicated host trait.
//!
//! B8 (cpufreq sysfs writes) and B9 (disk-standby watcher policy and
//! immediate standby) moved into `nastra-agent` in P2: the web layer never
//! touches `/sys` for these. This trait keeps the routers testable — tests
//! install a fake, production talks to the agent socket.

use crate::agent_client::AgentClient;

/// Host operations the agent executes that have no dedicated host seam.
pub trait AgentControl: Send + Sync {
    /// Apply CPU frequency scaling settings (B8). Every field optional, at
    /// least one required; the agent validates against hardware limits.
    fn apply_cpu_power(
        &self,
        governor: Option<&str>,
        min_freq_khz: Option<u64>,
        max_freq_khz: Option<u64>,
        energy_performance_preference: Option<&str>,
        boost: Option<bool>,
    ) -> Result<(), String>;

    /// Update the disk-standby watcher policy (B9). The agent persists the
    /// policy and adjusts its watcher accordingly.
    fn set_disk_sleep(&self, enabled: bool, idle_minutes: u32) -> Result<(), String>;

    /// Put one rotational disk into standby immediately (B9).
    fn sleep_disk(&self, device: &str) -> Result<(), String>;
}

/// Production control: requests over the agent socket.
#[derive(Debug, Clone)]
pub struct AgentAgentControl {
    client: AgentClient,
}

impl AgentAgentControl {
    /// Build the control for the configured agent socket.
    pub fn from_env() -> Self {
        Self {
            client: AgentClient::from_env(),
        }
    }
}

impl AgentControl for AgentAgentControl {
    fn apply_cpu_power(
        &self,
        governor: Option<&str>,
        min_freq_khz: Option<u64>,
        max_freq_khz: Option<u64>,
        energy_performance_preference: Option<&str>,
        boost: Option<bool>,
    ) -> Result<(), String> {
        self.client
            .apply_cpu_power(
                governor,
                min_freq_khz,
                max_freq_khz,
                energy_performance_preference,
                boost,
            )
            .map_err(|e| e.message)
    }

    fn set_disk_sleep(&self, enabled: bool, idle_minutes: u32) -> Result<(), String> {
        self.client
            .set_disk_sleep(enabled, idle_minutes)
            .map_err(|e| e.message)
    }

    fn sleep_disk(&self, device: &str) -> Result<(), String> {
        self.client.sleep_disk(device).map_err(|e| e.message)
    }
}
