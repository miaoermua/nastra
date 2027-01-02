//! Systemd backend abstraction.
//!
//! The real implementation talks to `org.freedesktop.systemd1` over the D-Bus
//! system bus via `zbus`. Every call is bounded by a 10 second timeout and
//! errors are mapped onto [`BackendError`]. The trait stays injectable so the
//! OS-independent parts remain unit tested against [`MockBackend`].

use nastra_protocol::ServiceUnit;
use std::time::Duration;

/// Every D-Bus round trip (and the job wait that follows it) is bounded by
/// this timeout.
pub const DBUS_TIMEOUT: Duration = Duration::from_secs(10);

/// D-Bus destination, path and interface for systemd's manager object.
const SYSTEMD_DEST: &str = "org.freedesktop.systemd1";
const SYSTEMD_PATH: &str = "/org/freedesktop/systemd1";
const SYSTEMD_MANAGER: &str = "org.freedesktop.systemd1.Manager";
const PROPERTIES_IFACE: &str = "org.freedesktop.DBus.Properties";
const JOB_IFACE: &str = "org.freedesktop.systemd1.Job";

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

impl std::fmt::Display for BackendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidUnitName(name) => write!(f, "invalid unit name: {name}"),
            Self::ServiceNotFound(name) => write!(f, "unit not found: {name}"),
            Self::Unsupported(msg) => write!(f, "unsupported: {msg}"),
            Self::Failed(msg) => write!(f, "backend failure: {msg}"),
        }
    }
}

impl std::error::Error for BackendError {}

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

impl UnitOp {
    /// Method name on `org.freedesktop.systemd1.Manager`.
    pub fn method(self) -> &'static str {
        match self {
            Self::Start => "StartUnit",
            Self::Stop => "StopUnit",
            Self::Restart => "RestartUnit",
            Self::Enable => "EnableUnit",
            Self::Disable => "DisableUnit",
        }
    }
}

/// Trait implemented by systemd (or a test double).
// Auto-trait bounds are irrelevant here: every impl is an owned Arc behind
// the shared backend handle, so the futures' Send-ness is decided by the
// impls, not this declaration.
#[allow(async_fn_in_trait)]
pub trait SystemdBackend: Send + Sync {
    /// Apply one whitelisted unit operation.
    async fn apply(&self, op: UnitOp, name: &str) -> Result<(), BackendError>;
    /// List all loaded units.
    async fn list_units(&self) -> Result<Vec<ServiceUnit>, BackendError>;
    /// Read the status of one unit.
    async fn get_unit_status(&self, name: &str) -> Result<ServiceUnit, BackendError>;
}

/// In-memory backend for tests.
#[derive(Debug, Default)]
pub struct MockBackend {
    units: std::collections::HashSet<String>,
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
    async fn apply(&self, op: UnitOp, name: &str) -> Result<(), BackendError> {
        if !is_valid_unit_name(name) {
            return Err(BackendError::InvalidUnitName(name.into()));
        }
        if !self.units.contains(name) {
            return Err(BackendError::ServiceNotFound(name.into()));
        }
        self.applied.lock().unwrap().push((op, name.to_string()));
        Ok(())
    }

    async fn list_units(&self) -> Result<Vec<ServiceUnit>, BackendError> {
        Ok(self
            .units
            .iter()
            .map(|name| ServiceUnit {
                name: name.clone(),
                description: String::new(),
                active_state: "active".into(),
                sub_state: "running".into(),
                load_state: "loaded".into(),
                enabled: true,
            })
            .collect())
    }

    async fn get_unit_status(&self, name: &str) -> Result<ServiceUnit, BackendError> {
        if !self.units.contains(name) {
            return Err(BackendError::ServiceNotFound(name.into()));
        }
        Ok(ServiceUnit {
            name: name.into(),
            description: String::new(),
            active_state: "active".into(),
            sub_state: "running".into(),
            load_state: "loaded".into(),
            enabled: true,
        })
    }
}

/// Real systemd backend over the D-Bus system bus.
pub struct ZbusSystemdBackend {
    conn: zbus::Connection,
}

impl ZbusSystemdBackend {
    /// Connect to the system bus with the standard timeout.
    pub async fn connect() -> Result<Self, BackendError> {
        let conn = tokio::time::timeout(DBUS_TIMEOUT, zbus::Connection::system())
            .await
            .map_err(|_| BackendError::Unsupported("system bus connection timed out".into()))?
            .map_err(|e| BackendError::Failed(format!("system bus connection failed: {e}")))?;
        Ok(Self { conn })
    }

    /// Build from an existing connection (lets tests run against a session
    /// bus or a fake bus without touching the real system bus).
    pub fn from_connection(conn: zbus::Connection) -> Self {
        Self { conn }
    }

    /// One bounded call to `org.freedesktop.systemd1.Manager`.
    async fn call_manager(
        &self,
        method: &str,
        body: &(impl serde::Serialize + zbus::zvariant::DynamicType),
    ) -> Result<zbus::Message, BackendError> {
        let fut = self.conn.call_method(
            Some(SYSTEMD_DEST),
            SYSTEMD_PATH,
            Some(SYSTEMD_MANAGER),
            method,
            body,
        );
        let message = tokio::time::timeout(DBUS_TIMEOUT, fut)
            .await
            .map_err(|_| {
                BackendError::Failed(format!(
                    "{method} timed out after {}s",
                    DBUS_TIMEOUT.as_secs()
                ))
            })?
            .map_err(|e| map_zbus_error(method, &e))?;
        Ok(message)
    }

    /// Read one string property from a D-Bus object.
    async fn get_string_property(
        &self,
        path: &str,
        interface: &str,
        property: &str,
    ) -> Result<String, BackendError> {
        let args = (interface.to_string(), property.to_string());
        let fut = self.conn.call_method(
            Some(SYSTEMD_DEST),
            path,
            Some(PROPERTIES_IFACE),
            "Get",
            &args,
        );
        let message = tokio::time::timeout(DBUS_TIMEOUT, fut)
            .await
            .map_err(|_| BackendError::Failed(format!("Properties({property}) timed out")))?
            .map_err(|e| map_zbus_error("Properties", &e))?;
        let value: zbus::zvariant::OwnedValue = message
            .body()
            .deserialize()
            .map_err(|e| BackendError::Failed(format!("Properties({property}) reply: {e}")))?;
        Ok(value
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .unwrap_or_default())
    }

    /// Wait until the queued job object disappears (job finished) or the
    /// overall timeout elapses. Job failure surfaces through the unit state
    /// on the next status read; v0.1 does not inspect job result codes.
    async fn wait_job(&self, job_path: &str) -> Result<(), BackendError> {
        let deadline = tokio::time::Instant::now() + DBUS_TIMEOUT;
        loop {
            let state = self.get_string_property(job_path, JOB_IFACE, "State").await;
            match state {
                // The job object is gone: systemd removes it when done.
                Err(_) => return Ok(()),
                Ok(_) if tokio::time::Instant::now() >= deadline => {
                    return Err(BackendError::Failed(format!(
                        "job {job_path} did not finish within {}s",
                        DBUS_TIMEOUT.as_secs()
                    )));
                }
                Ok(_) => tokio::time::sleep(Duration::from_millis(150)).await,
            }
        }
    }
}

/// Map a zbus error onto a [`BackendError`], recognising "unit not found".
fn map_zbus_error(method: &str, e: &zbus::Error) -> BackendError {
    match e {
        zbus::Error::MethodError(name, detail, _) => {
            let text = format!("{} {}", name.as_str(), detail.as_deref().unwrap_or(""));
            classify_error(method, &text)
        }
        other => classify_error(method, &other.to_string()),
    }
}

/// Classify an error string; "no such unit" style failures mean the unit is
/// missing, everything else is a backend failure.
fn classify_error(method: &str, text: &str) -> BackendError {
    if text.contains("NoSuchUnit") || text.contains("not-found") || text.contains("not found") {
        BackendError::ServiceNotFound(method.to_string())
    } else {
        BackendError::Failed(format!("{method}: {text}"))
    }
}

impl SystemdBackend for ZbusSystemdBackend {
    async fn apply(&self, op: UnitOp, name: &str) -> Result<(), BackendError> {
        if !is_valid_unit_name(name) {
            return Err(BackendError::InvalidUnitName(name.into()));
        }
        let message = self
            .call_manager(op.method(), &(name.to_string(), "replace".to_string()))
            .await?;
        // Job methods reply with (object path, job id); wait for the job to
        // finish so callers see failures instead of fire-and-forget success.
        if let Ok((job_path, _job_id)) = message
            .body()
            .deserialize::<(zbus::zvariant::OwnedObjectPath, u32)>()
        {
            self.wait_job(job_path.as_str()).await?;
        }
        Ok(())
    }

    async fn list_units(&self) -> Result<Vec<ServiceUnit>, BackendError> {
        let message = self.call_manager("ListUnits", &()).await?;
        // `ListUnits` replies with one struct per unit; the column layout
        // differs between systemd versions, so pick the deserializer from the
        // signature the bus actually sent instead of assuming one shape.
        //   systemd 257: a(ssssssouso) — name, description, load, active, sub,
        //                following, unit path, job id, job type, job path
        // Older (what the previous code assumed): a(sosssssuo) — name, unit
        // path, unit-file state, description, load, active, sub, job id, job
        // path. Only name/description/load/active/sub are used.
        let signature = message.body().signature().to_string();
        match signature.as_str() {
            "a(ssssssouso)" => {
                #[allow(clippy::type_complexity)]
                let rows: Vec<(
                    String,                          // unit name
                    String,                          // description
                    String,                          // load state
                    String,                          // active state
                    String,                          // sub state
                    String,                          // following unit (unused)
                    zbus::zvariant::OwnedObjectPath, // unit object path
                    u32,                             // job id
                    String,                          // job type
                    zbus::zvariant::OwnedObjectPath, // job object path
                )> = message
                    .body()
                    .deserialize()
                    .map_err(|e| BackendError::Failed(format!("ListUnits reply: {e}")))?;
                Ok(rows
                    .into_iter()
                    .map(
                        |(
                            name,
                            description,
                            load,
                            active,
                            sub,
                            _following,
                            _path,
                            _job_id,
                            _job_type,
                            _job_path,
                        )| {
                            ServiceUnit {
                                name,
                                description,
                                active_state: active,
                                sub_state: sub,
                                load_state: load,
                                // ListUnits does not carry unit-file state; a
                                // status read fills `enabled` precisely.
                                enabled: false,
                            }
                        },
                    )
                    .collect())
            }
            "a(sosssssuo)" => {
                #[allow(clippy::type_complexity)]
                let rows: Vec<(
                    String,                          // unit name
                    zbus::zvariant::OwnedObjectPath, // unit object path
                    String,                          // unit-file state
                    String,                          // description
                    String,                          // load state
                    String,                          // active state
                    String,                          // sub state
                    u32,                             // job id
                    zbus::zvariant::OwnedObjectPath, // job object path
                )> = message
                    .body()
                    .deserialize()
                    .map_err(|e| BackendError::Failed(format!("ListUnits reply: {e}")))?;
                Ok(rows
                    .into_iter()
                    .map(
                        |(
                            name,
                            _path,
                            _file_state,
                            description,
                            load,
                            active,
                            sub,
                            _job_id,
                            _job_path,
                        )| {
                            ServiceUnit {
                                name,
                                description,
                                active_state: active,
                                sub_state: sub,
                                load_state: load,
                                enabled: false,
                            }
                        },
                    )
                    .collect())
            }
            other => Err(BackendError::Failed(format!(
                "ListUnits reply: unexpected signature {other}"
            ))),
        }
    }

    async fn get_unit_status(&self, name: &str) -> Result<ServiceUnit, BackendError> {
        if !is_valid_unit_name(name) {
            return Err(BackendError::InvalidUnitName(name.into()));
        }
        let message = self.call_manager("GetUnit", &(name.to_string())).await?;
        let unit_path: zbus::zvariant::OwnedObjectPath = message
            .body()
            .deserialize()
            .map_err(|e| BackendError::Failed(format!("GetUnit reply: {e}")))?;

        let description = self
            .get_string_property(
                unit_path.as_str(),
                "org.freedesktop.systemd1.Unit",
                "Description",
            )
            .await
            .unwrap_or_default();
        let active_state = self
            .get_string_property(
                unit_path.as_str(),
                "org.freedesktop.systemd1.Unit",
                "ActiveState",
            )
            .await
            .unwrap_or_else(|_| "unknown".into());
        let sub_state = self
            .get_string_property(
                unit_path.as_str(),
                "org.freedesktop.systemd1.Unit",
                "SubState",
            )
            .await
            .unwrap_or_else(|_| "unknown".into());
        let load_state = self
            .get_string_property(
                unit_path.as_str(),
                "org.freedesktop.systemd1.Unit",
                "LoadState",
            )
            .await
            .unwrap_or_else(|_| "unknown".into());
        let unit_file_state = self
            .get_string_property(
                unit_path.as_str(),
                "org.freedesktop.systemd1.Unit",
                "UnitFileState",
            )
            .await
            .unwrap_or_default();
        Ok(ServiceUnit {
            name: name.into(),
            description,
            active_state,
            sub_state,
            load_state,
            enabled: matches!(
                unit_file_state.as_str(),
                "enabled" | "enabled-runtime" | "linked-runtime" | "alias" | "static"
            ),
        })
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
    fn unit_ops_map_to_dbus_methods() {
        assert_eq!(UnitOp::Start.method(), "StartUnit");
        assert_eq!(UnitOp::Stop.method(), "StopUnit");
        assert_eq!(UnitOp::Restart.method(), "RestartUnit");
        assert_eq!(UnitOp::Enable.method(), "EnableUnit");
        assert_eq!(UnitOp::Disable.method(), "DisableUnit");
    }

    #[tokio::test]
    async fn mock_backend_applies_whitelisted_ops() {
        let backend = MockBackend::with_units(["ssh.service"]);
        assert_eq!(backend.apply(UnitOp::Restart, "ssh.service").await, Ok(()));
        assert_eq!(
            backend.apply(UnitOp::Start, "missing.service").await,
            Err(BackendError::ServiceNotFound("missing.service".into()))
        );
        assert_eq!(
            backend.apply(UnitOp::Stop, "../bad").await,
            Err(BackendError::InvalidUnitName("../bad".into()))
        );
        assert_eq!(
            *backend.applied.lock().unwrap(),
            vec![(UnitOp::Restart, "ssh.service".to_string())]
        );
    }

    #[tokio::test]
    async fn mock_backend_lists_and_reads_units() {
        let backend = MockBackend::with_units(["ssh.service"]);
        let units = backend.list_units().await.unwrap();
        assert_eq!(units.len(), 1);
        assert_eq!(units[0].name, "ssh.service");
        assert!(backend.get_unit_status("ssh.service").await.is_ok());
        assert!(matches!(
            backend.get_unit_status("missing.service").await,
            Err(BackendError::ServiceNotFound(_))
        ));
    }

    #[test]
    fn maps_no_such_unit_to_service_not_found() {
        assert_eq!(
            classify_error(
                "StartUnit",
                "org.freedesktop.systemd1.NoSuchUnit no such unit"
            ),
            BackendError::ServiceNotFound("StartUnit".into())
        );
        assert_eq!(
            classify_error("StartUnit", "AccessDenied"),
            BackendError::Failed("StartUnit: AccessDenied".into())
        );
    }
}
