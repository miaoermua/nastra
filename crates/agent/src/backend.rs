//! Systemd backend abstraction.
//!
//! The Linux implementation is intentionally a stub for now: it validates
//! unit names and returns `Unsupported` until zbus/D-Bus integration lands.
//! Everything OS-independent is unit tested against `MockBackend`.

use std::collections::HashSet;

/// Errors returned by a privileged backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackendError {
    /// Unit name is not a valid systemd unit name.
    InvalidUnitName(String),
    /// Unit was not found.
    ServiceNotFound(String),
    /// Backend is not implemented on this host.
    Unsupported(String),
    /// Backend failed to perform the operation.
    Failed(String),
}

/// Validate a systemd unit name: no slashes, NULs, whitespace, or `..`.
pub fn is_valid_unit_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 256
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@' | ':' | '\\'))
        && !name.contains("..")
        && !name.starts_with('.')
        && !name.starts_with('-')
}

/// Typed operations accepted from `nastra-web`. Mirrors `AgentRequest` without
/// exposing any arbitrary command variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnitOp {
    Start,
    Stop,
    Restart,
    Enable,
    Disable,
}

/// Trait implemented by systemd (or a test double).
pub trait SystemdBackend: Send + Sync {
    fn apply(&self, op: UnitOp, name: &str) -> Result<(), BackendError>;
}

/// In-memory backend for tests.
#[derive(Debug, Default)]
pub struct MockBackend {
    units: HashSet<String>,
    pub applied: std::sync::Mutex<Vec<(UnitOp, String)>>,
}

impl MockBackend {
    pub fn with_units(units: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            units: units.into_iter().map(Into::into).collect(),
            applied: std::sync::Mutex::new(Vec::new()),
        }
    }
}

impl SystemdBackend for MockBackend {
    fn apply(&self, op: UnitOp, name: &str) -> Result<(), BackendError> {
        if !is_valid_unit_name(name) {
            return Err(BackendError::InvalidUnitName(name.into()));
        }
        if !self.units.contains(name) {
            return Err(BackendError::ServiceNotFound(name.into()));
        }
        self.applied.lock().unwrap().push((op, name.to_string()));
        Ok(())
    }
}

/// Linux systemd backend placeholder. No D-Bus calls yet.
pub struct SystemdStubBackend;

impl SystemdBackend for SystemdStubBackend {
    fn apply(&self, _op: UnitOp, name: &str) -> Result<(), BackendError> {
        if !is_valid_unit_name(name) {
            return Err(BackendError::InvalidUnitName(name.into()));
        }
        Err(BackendError::Unsupported(
            "systemd D-Bus operations are not implemented yet".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_unit_names() {
        assert!(is_valid_unit_name("ssh.service"));
        assert!(is_valid_unit_name("docker@default.service"));
        assert!(!is_valid_unit_name(""));
        assert!(!is_valid_unit_name("../evil.service"));
        assert!(!is_valid_unit_name("a b.service"));
        assert!(!is_valid_unit_name("-bad.service"));
        assert!(!is_valid_unit_name("a\0b"));
    }

    #[test]
    fn mock_backend_applies_whitelisted_ops() {
        let backend = MockBackend::with_units(["ssh.service"]);
        assert_eq!(backend.apply(UnitOp::Restart, "ssh.service"), Ok(()));
        assert_eq!(
            backend.apply(UnitOp::Start, "missing.service"),
            Err(BackendError::ServiceNotFound("missing.service".into()))
        );
        assert_eq!(
            backend.apply(UnitOp::Stop, "../bad"),
            Err(BackendError::InvalidUnitName("../bad".into()))
        );
        assert_eq!(
            *backend.applied.lock().unwrap(),
            vec![(UnitOp::Restart, "ssh.service".to_string())]
        );
    }

    #[test]
    fn stub_backend_rejects_bad_names_and_reports_unsupported() {
        let backend = SystemdStubBackend;
        assert!(matches!(
            backend.apply(UnitOp::Start, "../bad"),
            Err(BackendError::InvalidUnitName(_))
        ));
        assert!(matches!(
            backend.apply(UnitOp::Start, "ssh.service"),
            Err(BackendError::Unsupported(_))
        ));
    }
}
