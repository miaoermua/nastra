//! Library surface of `nastra-agent`.
//!
//! The agent binary serves the privileged Unix socket; `nastra-web` links
//! against this library to reuse the same systemd D-Bus backend (`zbus`) for
//! read-only unit queries and whitelisted unit operations, instead of keeping
//! a second implementation.

pub mod backend;
pub mod dispatch;
pub mod journald;
pub mod logind;

pub use journald::journald_available;
pub mod logfanout;
