//! logind D-Bus backend for safe reboot/shutdown (`docs/api.md` "安全重启与关机").
//!
//! The real implementation talks to `org.freedesktop.login1` over the D-Bus
//! system bus via `zbus`: `Manager.Reboot("scheduled")` and
//! `Manager.PowerOff("scheduled")`. Nastra never shells out to `systemctl`
//! or writes to `/proc/sys/requested`; logind applies its own policy
//! (InhibitDelayMaxUSec and friends) around these calls. Optional inhibitor
//! locks (`Manager.Inhibit`) let a protection window refuse accidental
//! reboots; the lock is released by closing the returned file descriptor.
//! The trait stays injectable so the OS-independent parts remain unit
//! tested against [`MockLogindBackend`].

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

/// Every D-Bus round trip is bounded by this timeout.
pub const LOGIND_TIMEOUT: Duration = Duration::from_secs(10);

/// D-Bus destination, path and interface for logind's manager object.
const LOGIND_DEST: &str = "org.freedesktop.login1";
const LOGIND_PATH: &str = "/org/freedesktop/login1";
const LOGIND_MANAGER: &str = "org.freedesktop.login1.Manager";

/// The two power actions Nastra exposes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerAction {
    Reboot,
    PowerOff,
}

impl PowerAction {
    /// Method name on `org.freedesktop.login1.Manager`.
    pub fn method(self) -> &'static str {
        match self {
            Self::Reboot => "Reboot",
            Self::PowerOff => "PowerOff",
        }
    }

    /// Wire name used in API paths and job actions.
    pub fn name(self) -> &'static str {
        match self {
            Self::Reboot => "reboot",
            Self::PowerOff => "shutdown",
        }
    }
}

/// Inhibit modes accepted by `Manager.Inhibit` (logind policy decides what
/// each one actually does).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InhibitMode {
    Delay,
    Block,
    Lock,
    Shutdown,
}

impl InhibitMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Delay => "delay",
            Self::Block => "block",
            Self::Lock => "lock",
            Self::Shutdown => "shutdown",
        }
    }
}

/// Errors returned by the logind backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogindError {
    /// logind is not present or not reachable (containers, dev hosts).
    Unsupported(String),
    /// The request was refused or failed (policy, permissions, bus error).
    Failed(String),
}

impl std::fmt::Display for LogindError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported(msg) => write!(f, "unsupported: {msg}"),
            Self::Failed(msg) => write!(f, "logind failure: {msg}"),
        }
    }
}

impl std::error::Error for LogindError {}

/// Trait implemented by logind (or a test double). Never a shell command.
#[allow(async_fn_in_trait)]
pub trait LogindBackend: Send + Sync {
    /// Request one scheduled power action through logind.
    async fn execute(&self, action: PowerAction) -> Result<(), LogindError>;
    /// Take an inhibitor lock; returns the cookie. The lock is held until
    /// [`Self::release_inhibit`] (or the process exits).
    async fn inhibit(
        &self,
        what: &str,
        who: &str,
        why: &str,
        mode: InhibitMode,
    ) -> Result<String, LogindError>;
    /// Release an inhibitor lock by cookie.
    async fn release_inhibit(&self, cookie: &str) -> Result<(), LogindError>;
}

/// In-memory backend for tests: records the calls, never reboots anything.
#[derive(Debug, Default)]
pub struct MockLogindBackend {
    pub executed: Mutex<Vec<PowerAction>>,
    pub inhibited: Mutex<Vec<(String, String, String, InhibitMode)>>,
    pub released: Mutex<Vec<String>>,
    /// Injected failure for the next call (method name → message).
    fail: Mutex<Option<String>>,
}

impl MockLogindBackend {
    pub fn new() -> Self {
        Self::default()
    }

    /// Make the next call fail with `message` (records the method name).
    pub fn failing_with(self, message: &str) -> Self {
        *self.fail.lock().unwrap() = Some(message.to_string());
        self
    }

    pub fn executed(&self) -> Vec<PowerAction> {
        self.executed.lock().unwrap().clone()
    }
}

impl LogindBackend for MockLogindBackend {
    async fn execute(&self, action: PowerAction) -> Result<(), LogindError> {
        if let Some(message) = self.fail.lock().unwrap().clone() {
            return Err(LogindError::Failed(message));
        }
        self.executed.lock().unwrap().push(action);
        Ok(())
    }

    async fn inhibit(
        &self,
        what: &str,
        who: &str,
        why: &str,
        mode: InhibitMode,
    ) -> Result<String, LogindError> {
        if let Some(message) = self.fail.lock().unwrap().clone() {
            return Err(LogindError::Failed(message));
        }
        let cookie = format!("cookie-{}", self.inhibited.lock().unwrap().len() + 1);
        self.inhibited
            .lock()
            .unwrap()
            .push((what.into(), who.into(), why.into(), mode));
        Ok(cookie)
    }

    async fn release_inhibit(&self, cookie: &str) -> Result<(), LogindError> {
        if let Some(message) = self.fail.lock().unwrap().clone() {
            return Err(LogindError::Failed(message));
        }
        self.released.lock().unwrap().push(cookie.to_string());
        Ok(())
    }
}

/// Real logind backend over the D-Bus system bus.
pub struct ZbusLogindBackend {
    conn: zbus::Connection,
    /// Inhibitor file descriptors keyed by cookie: logind releases the lock
    /// when the fd closes, so holding it here is what keeps the lock alive.
    inhibitors: Mutex<HashMap<String, zbus::zvariant::OwnedFd>>,
}

impl ZbusLogindBackend {
    /// Connect to the system bus with the standard timeout.
    pub async fn connect() -> Result<Self, LogindError> {
        let conn = tokio::time::timeout(LOGIND_TIMEOUT, zbus::Connection::system())
            .await
            .map_err(|_| LogindError::Unsupported("system bus connection timed out".into()))?
            .map_err(|e| classify_error("connect", &e.to_string()))?;
        Ok(Self {
            conn,
            inhibitors: Mutex::new(HashMap::new()),
        })
    }

    /// Build from an existing connection (lets tests run against a fake bus
    /// without touching the real system bus).
    pub fn from_connection(conn: zbus::Connection) -> Self {
        Self {
            conn,
            inhibitors: Mutex::new(HashMap::new()),
        }
    }

    /// One bounded call to `org.freedesktop.login1.Manager`.
    async fn call_manager(
        &self,
        method: &str,
        body: &(impl serde::Serialize + zbus::zvariant::DynamicType),
    ) -> Result<zbus::Message, LogindError> {
        let fut = self.conn.call_method(
            Some(LOGIND_DEST),
            LOGIND_PATH,
            Some(LOGIND_MANAGER),
            method,
            body,
        );
        let message = tokio::time::timeout(LOGIND_TIMEOUT, fut)
            .await
            .map_err(|_| {
                LogindError::Failed(format!(
                    "{method} timed out after {}s",
                    LOGIND_TIMEOUT.as_secs()
                ))
            })?
            .map_err(|e| classify_error(method, &e.to_string()))?;
        Ok(message)
    }
}

/// Map a zbus error string onto a [`LogindError`]: a missing service means
/// logind is not available, everything else is a failure.
fn classify_error(method: &str, text: &str) -> LogindError {
    if text.contains("ServiceUnknown") || text.contains("not available") {
        LogindError::Unsupported("systemd-logind is not available".to_string())
    } else {
        LogindError::Failed(format!("{method}: {text}"))
    }
}

impl LogindBackend for ZbusLogindBackend {
    async fn execute(&self, action: PowerAction) -> Result<(), LogindError> {
        // "scheduled": logind queues the action through systemd's job queue
        // and honors its own inhibit delay window.
        self.call_manager(action.method(), &("scheduled".to_string()))
            .await?;
        Ok(())
    }

    async fn inhibit(
        &self,
        what: &str,
        who: &str,
        why: &str,
        mode: InhibitMode,
    ) -> Result<String, LogindError> {
        let args = (
            what.to_string(),
            who.to_string(),
            why.to_string(),
            mode.as_str().to_string(),
        );
        let message = self.call_manager("Inhibit", &args).await?;
        let (cookie, fd): (String, zbus::zvariant::OwnedFd) = message
            .body()
            .deserialize()
            .map_err(|e| LogindError::Failed(format!("Inhibit reply: {e}")))?;
        self.inhibitors.lock().unwrap().insert(cookie.clone(), fd);
        Ok(cookie)
    }

    async fn release_inhibit(&self, cookie: &str) -> Result<(), LogindError> {
        // Dropping the held fd closes it, which is exactly how logind
        // releases the inhibitor lock.
        match self.inhibitors.lock().unwrap().remove(cookie) {
            Some(_fd) => Ok(()),
            None => Err(LogindError::Failed(format!(
                "no inhibitor lock held for cookie {cookie}"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn power_actions_map_to_dbus_methods_and_wire_names() {
        assert_eq!(PowerAction::Reboot.method(), "Reboot");
        assert_eq!(PowerAction::PowerOff.method(), "PowerOff");
        assert_eq!(PowerAction::Reboot.name(), "reboot");
        assert_eq!(PowerAction::PowerOff.name(), "shutdown");
        assert_eq!(InhibitMode::Delay.as_str(), "delay");
        assert_eq!(InhibitMode::Shutdown.as_str(), "shutdown");
    }

    #[tokio::test]
    async fn mock_backend_records_calls_without_rebooting() {
        let backend = MockLogindBackend::new();
        backend.execute(PowerAction::Reboot).await.unwrap();
        backend.execute(PowerAction::PowerOff).await.unwrap();
        assert_eq!(
            backend.executed(),
            vec![PowerAction::Reboot, PowerAction::PowerOff]
        );

        let cookie = backend
            .inhibit("sleep", "nastra", "backup running", InhibitMode::Delay)
            .await
            .unwrap();
        backend.release_inhibit(&cookie).await.unwrap();
        assert_eq!(
            *backend.inhibited.lock().unwrap(),
            vec![(
                "sleep".to_string(),
                "nastra".to_string(),
                "backup running".to_string(),
                InhibitMode::Delay
            )]
        );
        assert_eq!(*backend.released.lock().unwrap(), vec![cookie]);
    }

    #[tokio::test]
    async fn mock_backend_failure_injection() {
        let backend = MockLogindBackend::new().failing_with("AccessDenied");
        assert_eq!(
            backend.execute(PowerAction::Reboot).await,
            Err(LogindError::Failed("AccessDenied".into()))
        );
        assert!(backend.executed().is_empty());
    }

    #[test]
    fn missing_logind_service_is_unsupported_not_a_failure() {
        assert_eq!(
            classify_error("Reboot", "org.freedesktop.DBus.Error.ServiceUnknown"),
            LogindError::Unsupported("systemd-logind is not available".into())
        );
        assert!(matches!(
            classify_error("Reboot", "AccessDenied"),
            LogindError::Failed(_)
        ));
    }
}
