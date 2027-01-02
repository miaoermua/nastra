//! Library surface of `nastra-agent`.
//!
//! The agent binary serves the privileged Unix socket; `nastra-web` links
//! against this library to reuse the same systemd D-Bus backend (`zbus`) for
//! read-only unit queries and whitelisted unit operations, instead of keeping
//! a second implementation.

pub mod backend;
pub mod disk_sleep;
pub mod dispatch;
pub mod logind;
pub mod spawn;
pub mod workers;

// The journald reader is read-only observation and lives in `nastra-platform`
// so `nastra-web` can query the journal without linking this crate; the
// agent binary re-exports it for the selftest and the journal fan-out.
pub use nastra_platform::journald;

pub use nastra_platform::journald::journald_available;
pub mod logfanout;
