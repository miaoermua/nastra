//! Platform integration for Nastra.
//!
//! This is the only crate allowed to know about distributions, package
//! managers, and OS-specific paths. Everywhere else uses namespaced capability
//! names such as `container.docker-api`.
//!
//! Runtime probes are authoritative; package mappings are informational and
//! are used only to tell the user which packages provide a missing capability.

pub mod capability;
pub mod format;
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
