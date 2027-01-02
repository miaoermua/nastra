//! Platform integration for Nastra.
//!
//! This is the only crate allowed to know about distributions, package
//! managers, and OS-specific paths. Everywhere else uses namespaced capability
//! names such as `container.docker-api`.
//!
//! Runtime probes are authoritative; package mappings are informational and
//! are used only to tell the user which packages provide a missing capability.
//!
//! # Privileged vs observation APIs
//!
//! Every public entry point here is one of two kinds (docs/privileged-
//! architecture-plan.md, P1):
//!
//! - **Read-only observation** — safe for any Nastra process to call
//!   directly: `capability` (probes), `network` (interface listing),
//!   `storage` (lsblk/findmnt/mdadm/zpool/smartctl reads), `journald`
//!   (journal queries), the probe/planning halves of `power`, `format` and
//!   `mounts` (identity, refusals, mount-point policy, argv builders).
//! - **Privileged mutation** — needs root and is marked "Privileged" in its
//!   doc comments: `mounts::mount_device` / `mounts::umount_at` and
//!   `format::format_device` are executed by `nastra-agent` over its socket;
//!   `power::apply_cpu_power` and `power::sleep_disk` still run in-process
//!   and their migration to the agent is tracked separately.

pub mod capability;
pub mod format;
pub mod journald;
pub mod mounts;
pub mod network;
pub mod power;
pub mod shares;
pub mod storage;

pub use capability::*;
pub use format::*;
pub use mounts::*;
pub use network::*;
pub use power::*;
pub use shares::*;
pub use storage::*;
