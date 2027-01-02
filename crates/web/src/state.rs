//! Application state for `nastra-web`.
//!
//! Accounts, sessions, device tokens, jobs and module enable/disable intent
//! live in the Turso database through `nastra_core::db`. Units come from
//! `nastra-agent` over its privileged Unix socket and logs from a local
//! `journalctl` reader; when no agent is reachable the handle fails closed —
//! read-only enumeration answers empty and privileged operations report an
//! explicit unavailable error (tests inject a seeded handle instead).

use crate::agent_client::{AgentClient, AgentFormatHost, AgentMountHost, UnitOp};
use crate::power_host::{PowerHost, SystemPowerHost};
use crate::router::notifications::NotificationItem;
use crate::wallpaper;
use crate::wallpaper::WallpaperService;
use base64::Engine;
use nastra_core::db::{Db, DbError, JobRecord, SessionRecord};
use nastra_core::{LoginLimiter, PlanStore};
use nastra_module_sdk::{Manifest, ManifestError};
use nastra_platform::capability::{CapabilityRegistry, HostProbe, ProbeEvaluator};
use nastra_platform::{FormatHost, MountHost};
#[cfg(test)]
use nastra_protocol::ErrorCode;
use nastra_protocol::{
    ApiError, Event, Job, JobStatus, LocalizedName, LogEntry, LogQuery, ModuleState, ModuleSummary,
    ServiceUnit, SystemInfo,
};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::broadcast;

/// Cookie name for the session identifier.
pub const SESSION_COOKIE: &str = "nastra_session";
/// Cookie name for the CSRF token (readable by the SPA, not by JS writing cookies).
pub const CSRF_COOKIE: &str = "nastra_csrf";
/// Maximum failed logins per client key inside the window.
pub const LOGIN_MAX_ATTEMPTS: u32 = 5;
pub const LOGIN_WINDOW: Duration = Duration::from_secs(300);
/// Session lifetime (`docs/access.md`: default 7 days).
pub const SESSION_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// Directory holding installed module manifests
/// (`/usr/share/nastra/modules/<id>/manifest.toml`, docs/modules.md).
pub const MODULES_DIR: &str = "/usr/share/nastra/modules";
/// Environment override for the module directory (development and tests).
pub const MODULES_DIR_ENV: &str = "NASTRA_MODULES_DIR";

/// Shared systemd handle.
///
/// Production talks to `nastra-agent` over its privileged Unix socket: unit
/// reads and the five whitelisted unit operations execute in the agent
/// process, and this crate never links a D-Bus backend itself. When the
/// agent is unreachable the handle fails closed (P2): read-only enumeration
/// answers with an empty list, and every unit operation reports an explicit
/// unavailable error. There is deliberately no local fallback — privileged
/// operations never execute in the web process. [`SystemdHandle::Seeded`]
/// exists only in test builds, where the harness injects it directly.
#[derive(Clone)]
pub enum SystemdHandle {
    /// Unit reads and operations through the agent socket.
    Agent(Arc<AgentClient>),
    /// Test-only seeded list; `connect()` never returns this variant.
    #[cfg(test)]
    Seeded,
}

impl SystemdHandle {
    /// Build the agent-backed handle.
    ///
    /// The socket is probed once for the startup log, but the handle stays on
    /// the live client either way: the agent may still be starting (boot
    /// ordering, a `postinst` restart), and latching the web process as
    /// unavailable then would break every privileged operation until the next
    /// web restart. Each call dials the socket afresh and fails closed with
    /// an explicit error while the agent is down, picking it up again as soon
    /// as it answers. No path falls back to local execution.
    pub async fn connect() -> Self {
        let client = AgentClient::from_env();
        if let Err(e) = client.list_units() {
            tracing::warn!(
                error = %e.message,
                "nastra-agent not reachable yet; privileged operations fail until it is"
            );
        }
        Self::Agent(Arc::new(client))
    }

    /// List all units through the agent. Read-only enumeration: when the
    /// agent is unreachable this answers with an empty list, never a locally
    /// invented one.
    pub async fn list_units(&self, fallback: &RwLock<Vec<ServiceUnit>>) -> Vec<ServiceUnit> {
        match self {
            Self::Agent(client) => match client.list_units() {
                Ok(units) => {
                    *fallback.write().unwrap() = units.clone();
                    units
                }
                Err(e) => {
                    tracing::warn!(error = %e.message, "agent unit list failed; serving empty list");
                    Vec::new()
                }
            },
            #[cfg(test)]
            Self::Seeded => fallback.read().unwrap().clone(),
        }
    }

    /// Read one unit through the agent (read-only).
    pub async fn get_unit(
        &self,
        fallback: &RwLock<Vec<ServiceUnit>>,
        name: &str,
    ) -> Result<ServiceUnit, ApiError> {
        let _ = fallback; // only the test-only arm reads it
        match self {
            Self::Agent(client) => client.get_unit(name),
            #[cfg(test)]
            Self::Seeded => fallback
                .read()
                .unwrap()
                .iter()
                .find(|unit| unit.name == name)
                .cloned()
                .ok_or_else(|| {
                    ApiError::new(
                        ErrorCode::ServiceNotFound,
                        format!("service {name} not found"),
                    )
                }),
        }
    }

    /// Apply one whitelisted unit operation through the agent. There is no
    /// local fallback: when the agent is unreachable the operation fails
    /// with an explicit unavailable error and nothing runs in this process.
    pub async fn apply(
        &self,
        fallback: &RwLock<Vec<ServiceUnit>>,
        op: UnitOp,
        name: &str,
    ) -> Result<(), ApiError> {
        let result = match self {
            Self::Agent(client) => client.unit_op(op, name),
            #[cfg(test)]
            Self::Seeded => {
                let known = fallback.read().unwrap().iter().any(|u| u.name == name);
                if known {
                    Ok(())
                } else {
                    Err(ApiError::new(
                        ErrorCode::ServiceNotFound,
                        format!("service {name} not found"),
                    ))
                }
            }
        };
        if result.is_ok()
            && let Some(unit) = fallback
                .write()
                .unwrap()
                .iter_mut()
                .find(|u| u.name == name)
        {
            match op {
                UnitOp::Start | UnitOp::Restart => {
                    unit.active_state = "active".into();
                    unit.sub_state = "running".into();
                }
                UnitOp::Stop => {
                    unit.active_state = "inactive".into();
                    unit.sub_state = "dead".into();
                }
                UnitOp::Enable => unit.enabled = true,
                UnitOp::Disable => unit.enabled = false,
            }
        }
        result
    }
}

/// A live web session (never contains the raw session id).
#[derive(Debug, Clone)]
pub struct Session {
    pub username: String,
    pub csrf_token: String,
    pub expires_at: u64,
    /// Hashed session id of the browser session, used to mark the `current`
    /// entry in `GET /api/v1/auth/sessions`. Empty for bearer-token clients,
    /// which are not browser sessions.
    pub id: String,
}

/// Shared application state.
#[derive(Clone)]
pub struct AppState {
    pub db: Db,
    pub login_limiter: LoginLimiter,
    pub plans: Arc<Mutex<PlanStore>>,
    pub modules: Arc<RwLock<HashMap<String, ModuleSummary>>>,
    pub units: Arc<RwLock<Vec<ServiceUnit>>>,
    pub logs: Arc<RwLock<Vec<LogEntry>>>,
    /// Shared systemd backend (real D-Bus on Linux, mock off-target).
    pub systemd: SystemdHandle,
    pub events: broadcast::Sender<Event>,
    pub log_events: broadcast::Sender<Event>,
    /// Per-user notification fan-out for `GET /api/v1/notifications/stream`.
    pub notification_events: broadcast::Sender<NotificationItem>,
    /// Shared sysinfo handle for the resource snapshot endpoint; kept between
    /// polls so CPU percentages are a delta against the previous call.
    pub sys: Arc<Mutex<sysinfo::System>>,
    /// Previous disk/network counters for rate and busy-percent deltas.
    pub resource_io: Arc<Mutex<crate::router::resources::ResourceIoState>>,
    /// Disk standby policy shared with the background idle watcher.
    pub disk_sleep: Arc<Mutex<crate::disk_sleep::DiskSleepRuntime>>,
    /// First-boot initialization code; empty once consumed. Behind a lock so
    /// the login handler can clear it after creating the admin account.
    pub init_code: Arc<RwLock<String>>,
    /// Lazily started `journalctl -f` bridge feeding the log SSE stream.
    journal_follow: Arc<tokio::sync::OnceCell<()>>,
    /// Capability registry used to evaluate module manifest conditions.
    pub capabilities: CapabilityRegistry,
    /// Capability probe evaluator (real host probes in production, fake in
    /// tests). Swappable at runtime so tests can install a fake probe after
    /// the state — and every clone of it, the router included — see the
    /// shared inner Arc.
    pub probe: Arc<RwLock<Arc<dyn ProbeEvaluator + Send + Sync>>>,
    /// Socket directory for out-of-process module backends; `None` uses
    /// [`crate::modules_proxy::MODULE_SOCK_DIR`].
    pub module_sock_dir: Option<std::path::PathBuf>,
    /// Mount/unmount host (util-linux `mount`/`umount` on a real host, a mock
    /// in tests). Nested like `probe` so tests can swap the host after the
    /// state — and every clone of it, the router included — share the inner
    /// Arc.
    pub mounts: Arc<RwLock<Arc<dyn MountHost>>>,
    /// Format host (wipefs/mkfs on a real host, a mock in tests). Same
    /// nesting as `mounts` so tests can swap it after the state is built.
    pub formats: Arc<RwLock<Arc<dyn FormatHost>>>,
    /// Power host (logind probes and execution on a real host, a mock in
    /// tests). Same nesting as `mounts` so tests can swap it after the
    /// state is built.
    pub power: Arc<RwLock<Arc<dyn PowerHost>>>,
    /// Agent IPC control for host operations that have no host seam: CPU
    /// frequency scaling apply (B8) and the disk-standby watcher policy
    /// (B9). Nested like `power` so tests can swap in a fake; production
    /// talks to the agent socket.
    pub agent: Arc<RwLock<Arc<dyn crate::agent_control::AgentControl>>>,
    /// One-time WebAuthn challenges, in memory: a restart drops any pending
    /// registration or passkey login, which simply has to be restarted.
    pub passkey_challenges: Arc<crate::webauthn::ChallengeStore>,
    /// Pending TOTP secrets during enrolment (`docs/api.md`, "2FA"): username
    /// → base32 secret, valid until confirmed or replaced. In memory only.
    pub totp_pending: Arc<Mutex<HashMap<String, String>>>,
    /// Desktop wallpaper cache and uploads (Bing daily image, user files).
    pub wallpaper: WallpaperService,
    /// Built-in TLS: certificate store view, dynamic resolver and the
    /// optional HTTPS / redirect listeners.
    pub tls: Arc<crate::tls::TlsManager>,
}

fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Hash a cookie secret before it touches the database.
pub(crate) fn hash_secret(secret: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(secret.as_bytes());
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(hasher.finalize())
}

fn job_from_record(record: &JobRecord) -> Job {
    Job {
        id: record.id.clone(),
        status: record.status,
        action: record.action.clone(),
        target: record.target.clone(),
        error: record.error.clone(),
        created_at: record.created_at,
        finished_at: record.finished_at,
    }
}

impl AppState {
    /// Data directory of this process: the directory holding the database
    /// file (`NASTRA_DB_PATH`'s parent when set, else `/var/lib/nastra` from
    /// `docs/config.md`). Backups live under `<data_dir>/backups`.
    pub fn data_dir(&self) -> std::path::PathBuf {
        self.db
            .path()
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(std::path::Path::to_path_buf)
            .unwrap_or_else(|| std::path::PathBuf::from("."))
    }

    /// Build state on top of an opened, migrated database: seeds the built-in
    /// module list, applies the stored enable/disable intent, and loads or
    /// generates the first-boot initialization code (per `docs/security.md`,
    /// no default password). The code is stored in the settings table so it
    /// survives restarts until the admin account is created, and is logged to
    /// the local console by `main`.
    /// Production state: everything privileged goes through the agent, and
    /// an unreachable agent fails closed.
    pub async fn open(db: Db) -> Result<Self, DbError> {
        Self::build(db, SystemdHandle::connect().await).await
    }

    /// Test/development state: the seeded systemd handle keeps route tests
    /// runnable without an agent; privileged operations still fail closed
    /// through the agent client when invoked for real.
    #[cfg(test)]
    pub async fn open_for_tests(db: Db) -> Result<Self, DbError> {
        Self::build(db, SystemdHandle::Seeded).await
    }

    async fn build(db: Db, systemd: SystemdHandle) -> Result<Self, DbError> {
        let (events, _) = broadcast::channel(256);
        let (log_events, _) = broadcast::channel(1024);
        let (notification_events, _) = broadcast::channel(256);
        let mut system = sysinfo::System::new();
        system.refresh_cpu_usage();
        system.refresh_memory();
        system.refresh_processes(sysinfo::ProcessesToUpdate::All);
        let mut modules = HashMap::new();
        for (id, zh, en, provider, state) in [
            (
                "services",
                "服务",
                "Services",
                "systemd",
                ModuleState::Active,
            ),
            ("logs", "日志", "Logs", "journald", ModuleState::Active),
            (
                "files",
                "文件",
                "Files",
                "builtin",
                if crate::files::allowed_dirs().is_empty() {
                    ModuleState::Unavailable
                } else {
                    ModuleState::Active
                },
            ),
            (
                "settings",
                "设置",
                "Settings",
                "builtin",
                ModuleState::Active,
            ),
        ] {
            modules.insert(
                id.to_string(),
                ModuleSummary {
                    id: id.into(),
                    version: "0.1.0".into(),
                    name: LocalizedName {
                        zh: zh.into(),
                        en: en.into(),
                    },
                    state,
                    provider: provider.into(),
                    reason: if state == ModuleState::Unavailable {
                        Some("no allowed directories configured".into())
                    } else {
                        None
                    },
                    permissions: vec![format!("{id}.read")],
                    providers: vec![provider.into()],
                    external_urls: None,
                },
            );
        }
        let units = vec![
            Self::unit("ssh.service", "OpenSSH server", "active", "running", true),
            Self::unit(
                "nginx.service",
                "nginx web server",
                "inactive",
                "dead",
                false,
            ),
            Self::unit(
                "nastra-agent.service",
                "Nastra privileged agent",
                "active",
                "running",
                true,
            ),
        ];
        // Demo entries keep the logs endpoint usable on development hosts
        // without journald. On a real host the journal is the source of
        // truth, and seeded demo lines must not leak into it (found while
        // debugging on the Debian 13 target: fake timestamp-1 entries were
        // merged into the real journal stream).
        let logs = if nastra_platform::journald::journald_available() {
            Vec::new()
        } else {
            vec![
                Self::log(1, "ssh.service", 6, "Accepted connection"),
                Self::log(2, "nginx.service", 4, "worker starting"),
            ]
        };
        let disk_sleep_config = crate::disk_sleep::load_config(&db).await?;
        let tls_settings = crate::tls::TlsSettings {
            https_enabled: db
                .get_setting(crate::tls::SETTING_HTTPS_ENABLED)
                .await?
                .map(|value| value != "false")
                .unwrap_or(true),
            redirect_enabled: db
                .get_setting(crate::tls::SETTING_REDIRECT_ENABLED)
                .await?
                .map(|value| value == "true")
                .unwrap_or(false),
        };
        let state = Self {
            db,
            systemd,
            login_limiter: LoginLimiter::new(LOGIN_MAX_ATTEMPTS, LOGIN_WINDOW),
            plans: Arc::new(Mutex::new(PlanStore::new())),
            modules: Arc::new(RwLock::new(modules)),
            units: Arc::new(RwLock::new(units)),
            logs: Arc::new(RwLock::new(logs)),
            events,
            log_events,
            notification_events,
            sys: Arc::new(Mutex::new(system)),
            resource_io: Arc::new(Mutex::new(Default::default())),
            disk_sleep: Arc::new(Mutex::new(crate::disk_sleep::DiskSleepRuntime {
                config: disk_sleep_config,
                revision: 0,
            })),
            init_code: Arc::new(RwLock::new(uuid::Uuid::new_v4().simple().to_string())),
            journal_follow: Arc::new(tokio::sync::OnceCell::new()),
            capabilities: CapabilityRegistry::builtin()
                .expect("built-in capability registry is malformed"),
            probe: Arc::new(RwLock::new(
                Arc::new(HostProbe) as Arc<dyn ProbeEvaluator + Send + Sync>
            )),
            module_sock_dir: std::env::var_os(crate::modules_proxy::MODULE_SOCK_DIR_ENV)
                .map(std::path::PathBuf::from),
            mounts: Arc::new(RwLock::new(
                Arc::new(AgentMountHost::new()) as Arc<dyn MountHost>
            )),
            formats: Arc::new(RwLock::new(
                Arc::new(AgentFormatHost::new()) as Arc<dyn FormatHost>
            )),
            power: Arc::new(RwLock::new(
                Arc::new(SystemPowerHost::new()) as Arc<dyn PowerHost>
            )),
            agent: Arc::new(RwLock::new(
                Arc::new(crate::agent_control::AgentAgentControl::from_env())
                    as Arc<dyn crate::agent_control::AgentControl>,
            )),
            passkey_challenges: Arc::new(crate::webauthn::ChallengeStore::new()),
            totp_pending: Arc::new(Mutex::new(HashMap::new())),
            wallpaper: WallpaperService::new(wallpaper::default_dir()),
            tls: crate::tls::TlsManager::new(
                crate::tls::certs_dir(),
                crate::tls::Endpoints::default(),
                tls_settings,
            ),
        };
        state.load_module_intent().await?;
        state.load_module_manifests();
        crate::router::settings::load_stored_external_urls(&state).await?;
        state.load_or_create_init_code().await?;
        Ok(state)
    }

    /// Discover installed modules from the manifest directory
    /// (`docs/modules.md`). Built-in modules keep their seeded entries;
    /// manifest modules are added as `Unavailable` until their conditions
    /// pass, with the reason naming what is missing. Invalid manifests are
    /// logged and skipped, not fatal: one broken third-party module must not
    /// keep the desktop from starting.
    pub fn load_module_manifests(&self) {
        let dir = std::env::var_os(MODULES_DIR_ENV)
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from(MODULES_DIR));
        self.load_module_manifests_from(&dir);
    }

    /// Manifest loading against an explicit directory (tests inject a
    /// temporary one; production always uses [`MODULES_DIR`]).
    pub fn load_module_manifests_from(&self, dir: &std::path::Path) {
        let manifests = match nastra_module_sdk::load_registry(dir) {
            Ok(list) => list,
            Err(ManifestError::Validation(msg)) if msg.starts_with("cannot read") => {
                // No module directory installed (typical for development
                // hosts): the built-in module list is the whole desktop.
                return;
            }
            Err(e) => {
                tracing::warn!(error = %e, dir = %dir.display(), "module registry load failed");
                return;
            }
        };
        let distro = distro_key();
        let mut modules = self.modules.write().unwrap();
        for manifest in manifests {
            if modules.contains_key(&manifest.id) {
                // Built-in modules (settings, services, logs, files) keep
                // their seeded state; the manifest only confirms presence.
                continue;
            }
            let state = module_manifest_state(
                &manifest,
                &self.capabilities,
                &distro,
                self.probe_evaluator().as_ref(),
            );
            let reason = if state == ModuleState::Unavailable {
                Some(module_unavailable_reason(
                    &manifest,
                    &self.capabilities,
                    &distro,
                    self.probe_evaluator().as_ref(),
                ))
            } else {
                None
            };
            let mut summary = manifest_module_summary(&manifest, state);
            summary.reason = reason;
            modules.insert(manifest.id.clone(), summary);
        }
    }

    /// Apply the persisted module enable/disable intent (`settings` table) to
    /// the seeded module list.
    async fn load_module_intent(&self) -> Result<(), DbError> {
        let ids: Vec<String> = self.modules.read().unwrap().keys().cloned().collect();
        for id in ids {
            if let Some(enabled) = self.db.module_enabled(&id).await? {
                let mut modules = self.modules.write().unwrap();
                if let Some(module) = modules.get_mut(&id)
                    && module.state != ModuleState::Unavailable
                {
                    module.state = if enabled {
                        ModuleState::Active
                    } else {
                        ModuleState::Disabled
                    };
                }
            }
        }
        Ok(())
    }

    fn unit(name: &str, description: &str, active: &str, sub: &str, enabled: bool) -> ServiceUnit {
        ServiceUnit {
            name: name.into(),
            description: description.into(),
            active_state: active.into(),
            sub_state: sub.into(),
            load_state: "loaded".into(),
            enabled,
        }
    }

    /// Build a unit record for tests (public so router tests can seed the
    /// fallback unit list).
    pub fn test_unit(name: &str, active: bool) -> ServiceUnit {
        Self::unit(
            name,
            "",
            if active { "active" } else { "inactive" },
            if active { "running" } else { "dead" },
            false,
        )
    }

    /// Snapshot of the current capability probe evaluator (shared by every
    /// clone of this state).
    pub fn probe_evaluator(&self) -> Arc<dyn ProbeEvaluator + Send + Sync> {
        self.probe.read().unwrap().clone()
    }

    /// Swap the capability probe evaluator (tests install a fake probe so
    /// the shares routes report managed backends).
    pub fn set_probe(&self, probe: Arc<dyn ProbeEvaluator + Send + Sync>) {
        *self.probe.write().unwrap() = probe;
    }

    /// Snapshot of the mount host (shared by every clone of this state).
    pub fn mount_host(&self) -> Arc<dyn MountHost> {
        self.mounts.read().unwrap().clone()
    }

    /// Swap the mount host (tests install a mock so no real `mount` runs).
    pub fn set_mount_host(&self, host: Arc<dyn MountHost>) {
        *self.mounts.write().unwrap() = host;
    }

    /// Snapshot of the format host (shared by every clone of this state).
    pub fn format_host(&self) -> Arc<dyn FormatHost> {
        self.formats.read().unwrap().clone()
    }

    /// Swap the format host (tests install a mock so no real `wipefs`/`mkfs`
    /// runs).
    pub fn set_format_host(&self, host: Arc<dyn FormatHost>) {
        *self.formats.write().unwrap() = host;
    }

    /// Snapshot of the power host (shared by every clone of this state).
    pub fn power_host(&self) -> Arc<dyn PowerHost> {
        self.power.read().unwrap().clone()
    }

    /// Swap the power host (tests install a mock so nothing real is ever
    /// rebooted or shut down).
    pub fn set_power_host(&self, host: Arc<dyn PowerHost>) {
        *self.power.write().unwrap() = host;
    }

    /// Swap the agent control (tests install a fake so nothing real is ever
    /// written to sysfs or put into standby).
    pub fn set_agent_control(&self, control: Arc<dyn crate::agent_control::AgentControl>) {
        *self.agent.write().unwrap() = control;
    }

    fn log(timestamp: u64, unit: &str, priority: u8, message: &str) -> LogEntry {
        LogEntry {
            timestamp,
            unit: unit.into(),
            priority,
            message: message.into(),
            cursor: format!("s={timestamp};i=1"),
        }
    }

    pub fn system_info(&self) -> SystemInfo {
        SystemInfo {
            hostname: std::env::var("HOSTNAME").unwrap_or_else(|_| "localhost".into()),
            distro: distro_name(),
            kernel: kernel_release(),
            uptime_seconds: uptime_seconds(),
        }
    }

    /// Create a persisted session. Returns the raw session id for the cookie;
    /// only its hash is stored. `user_agent` is captured for the session list.
    pub async fn create_session(
        &self,
        username: &str,
        user_agent: Option<String>,
    ) -> Result<(String, Session), DbError> {
        let raw_id = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let csrf_token = uuid::Uuid::new_v4().simple().to_string();
        let created_at = now_seconds();
        let expires_at = created_at + SESSION_TTL.as_secs();
        let stored_id = hash_secret(&raw_id);
        self.db
            .create_session(&SessionRecord {
                id: stored_id.clone(),
                username: username.into(),
                csrf_token: csrf_token.clone(),
                created_at,
                expires_at,
                user_agent: user_agent.filter(|agent| !agent.trim().is_empty()),
                last_seen_at: Some(created_at),
            })
            .await?;
        let session = Session {
            username: username.into(),
            csrf_token,
            expires_at,
            id: stored_id,
        };
        Ok((raw_id, session))
    }

    pub async fn destroy_session(&self, raw_id: &str) -> Result<bool, DbError> {
        self.db.delete_session(&hash_secret(raw_id)).await
    }

    /// Look up a live session by the raw cookie value, refreshing
    /// `last_seen_at` so the session list reports recent activity.
    pub async fn session(&self, raw_id: &str) -> Result<Option<Session>, DbError> {
        let hashed = hash_secret(raw_id);
        let now = now_seconds();
        let record = self.db.session_by_id(&hashed, now).await?;
        if let Some(record) = &record {
            self.db.touch_session(&record.id, now).await?;
        }
        Ok(record.map(|r| Session {
            username: r.username,
            csrf_token: r.csrf_token,
            expires_at: r.expires_at,
            id: r.id,
        }))
    }

    /// Load the stored first-boot initialization code, generating and
    /// persisting one when absent. Once any account exists the code is
    /// consumed and this returns an empty string (docs/security.md: the code
    /// is single-use and only needed before the admin account exists).
    pub async fn load_or_create_init_code(&self) -> Result<(), DbError> {
        let existing = self.db.get_setting("init_code").await?;
        let has_users = self.db.count_users().await? > 0;
        match existing {
            Some(code) if !has_users => {
                *self.init_code.write().unwrap() = code;
            }
            Some(_) => {
                // Accounts exist: the code can never be used again.
                self.db.delete_setting("init_code").await?;
                self.init_code.write().unwrap().clear();
            }
            None if has_users => {
                self.init_code.write().unwrap().clear();
            }
            None => {
                let generated = self.init_code.read().unwrap().clone();
                self.db.set_setting("init_code", &generated).await?;
            }
        }
        Ok(())
    }

    /// Current initialization code for `main` to log and for the login
    /// handler to compare against.
    pub fn current_init_code(&self) -> String {
        self.init_code.read().unwrap().clone()
    }

    pub fn emit_event(&self, event: Event) {
        let _ = self.events.send(event);
    }

    /// Start the `journalctl -f` bridge once per process: every journal line
    /// is routed through [`Self::emit_log`], so SSE subscribers and the
    /// in-memory buffer see real system logs alongside the audit lines this
    /// process emits. No-op on hosts without a journal (and a no-op when the
    /// bridge is already running).
    pub async fn ensure_journal_follow(&self) {
        if !nastra_platform::journald::journald_available() {
            return;
        }
        let state = self.clone();
        let _ = self
            .journal_follow
            .get_or_init(|| async move {
                let (tx, mut rx) = tokio::sync::mpsc::channel::<LogEntry>(256);
                match nastra_platform::journald::follow(
                    &nastra_platform::journald::JournalQuery::default(),
                    tx,
                ) {
                    Ok(_child) => {
                        tracing::info!("journald follow active");
                        tokio::spawn(async move {
                            while let Some(entry) = rx.recv().await {
                                state.emit_log(entry);
                            }
                        });
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "journald follow unavailable");
                    }
                }
            })
            .await;
    }

    pub fn emit_log(&self, entry: LogEntry) {
        self.logs.write().unwrap().push(entry.clone());
        let _ = self.log_events.send(Event::LogEntry { entry });
    }

    /// Query logs from journald (`journalctl -o json`). The in-memory buffer
    /// only holds entries this process produced (audit lines) and is merged
    /// into the result; when `journalctl` is unavailable (development hosts),
    /// the buffer alone is served so the endpoint stays usable.
    pub async fn query_logs(&self, query: &LogQuery) -> Vec<LogEntry> {
        let mut entries = Vec::new();
        if nastra_platform::journald::journald_available() {
            let jq = nastra_platform::journald::JournalQuery {
                unit: query.unit.clone(),
                kernel: query.kernel,
                priority: query.priority,
                since: query.since,
                until: None,
            };
            match nastra_platform::journald::query(&jq).await {
                Ok(list) => entries = list,
                Err(e) => {
                    tracing::warn!(error = %e, "journald query failed; serving buffer");
                }
            }
        }
        if entries.is_empty() {
            entries = self.buffered_logs(query);
        } else if query.unit.is_none() && !query.kernel {
            // Merge the audit lines this process emitted into the journal
            // stream, newest last.
            let buffered = self.buffered_logs(query);
            let mut merged: Vec<LogEntry> = buffered.into_iter().chain(entries).collect();
            merged.sort_by_key(|e| e.timestamp);
            entries = merged;
        }
        entries
    }

    /// Filter the in-memory buffer the way `LogQuery` describes.
    fn buffered_logs(&self, query: &LogQuery) -> Vec<LogEntry> {
        self.logs
            .read()
            .unwrap()
            .iter()
            .filter(|e| {
                if let Some(unit) = &query.unit
                    // Match the raw name or its `.service`-completed form so
                    // `?unit=ssh` finds audit lines stored as `ssh.service`,
                    // mirroring the journald-side normalization.
                    && e.unit != *unit
                    && e.unit != nastra_platform::journald::normalize_unit(unit)
                {
                    return false;
                }
                if query.kernel && e.unit != "kernel" {
                    return false;
                }
                if let Some(max_priority) = query.priority
                    && e.priority > max_priority
                {
                    return false;
                }
                if let Some(since) = query.since
                    && e.timestamp < since
                {
                    return false;
                }
                true
            })
            .cloned()
            .collect()
    }

    /// Persist a new job in the `queued` state, per `docs/tasks.md`.
    pub async fn create_job(
        &self,
        action: impl Into<String>,
        target: impl Into<String>,
    ) -> Result<Job, DbError> {
        let record = JobRecord {
            id: format!("job-{}", uuid::Uuid::new_v4().simple()),
            status: JobStatus::Queued,
            action: action.into(),
            target: target.into(),
            progress: None,
            result: None,
            error_code: None,
            error: None,
            created_at: now_seconds(),
            started_at: None,
            finished_at: None,
        };
        self.db.insert_job(&record).await?;
        let job = job_from_record(&record);
        self.emit_event(Event::JobProgress { job: job.clone() });
        Ok(job)
    }

    /// Move a job to a terminal state, persist it, and emit `job.finished`.
    pub async fn finish_job(
        &self,
        id: &str,
        status: JobStatus,
        error: Option<String>,
    ) -> Result<Option<Job>, DbError> {
        let error_code = error.as_ref().map(|_| status_code(status).to_string());
        let updated = self
            .db
            .update_job(id, status, None, None, error_code, error, now_seconds())
            .await?;
        if !updated {
            return Ok(None);
        }
        let Some(record) = self.db.job_by_id(id).await? else {
            return Ok(None);
        };
        let job = job_from_record(&record);
        self.emit_event(Event::JobFinished { job: job.clone() });
        Ok(Some(job))
    }

    pub async fn job(&self, id: &str) -> Result<Option<Job>, DbError> {
        Ok(self.db.job_by_id(id).await?.as_ref().map(job_from_record))
    }
}

/// Evaluate a manifest's conditions into a module state using the given
/// registry: every condition must pass (path exists, capabilities probed
/// available) for the module to be `Active`.
fn module_manifest_state(
    manifest: &Manifest,
    registry: &CapabilityRegistry,
    distro: &str,
    evaluator: &(impl ProbeEvaluator + ?Sized),
) -> ModuleState {
    for condition in &manifest.conditions {
        if let Some(path) = &condition.path_exists
            && !std::path::Path::new(path).exists()
        {
            return ModuleState::Unavailable;
        }
        if !registry
            .missing(&condition.requires, distro, evaluator)
            .is_empty()
        {
            return ModuleState::Unavailable;
        }
    }
    ModuleState::Active
}

/// Build the module summary for a manifest-discovered module.
fn manifest_module_summary(manifest: &Manifest, state: ModuleState) -> ModuleSummary {
    ModuleSummary {
        id: manifest.id.clone(),
        version: manifest.version.clone(),
        name: LocalizedName {
            zh: manifest.name.zh.clone(),
            en: manifest.name.en.clone(),
        },
        state,
        provider: manifest.providers.first().cloned().unwrap_or_default(),
        reason: None,
        permissions: manifest.permissions.clone(),
        providers: manifest.providers.clone(),
        external_urls: manifest
            .external
            .clone()
            .map(|e| nastra_protocol::ExternalUrls {
                internal: e.urls.internal,
                external: e.urls.external,
            }),
    }
}

/// Human-facing reason for an unavailable manifest module: the first failed
/// condition, naming the missing path or capability plus its package hints
/// (docs/modules.md: tell the user which packages provide it).
fn module_unavailable_reason(
    manifest: &Manifest,
    registry: &CapabilityRegistry,
    distro: &str,
    evaluator: &(impl ProbeEvaluator + ?Sized),
) -> String {
    for condition in &manifest.conditions {
        if let Some(path) = &condition.path_exists
            && !std::path::Path::new(path).exists()
        {
            return format!("missing path: {path}");
        }
        let missing = registry.missing(&condition.requires, distro, evaluator);
        if let Some(outcome) = missing.first() {
            if outcome.suggested_packages.is_empty() {
                return format!("missing capability: {}", outcome.name);
            }
            return format!(
                "missing capability: {} (install: {})",
                outcome.name,
                outcome.suggested_packages.join(", ")
            );
        }
    }
    "conditions not met".into()
}

/// Resolve the distro key used for package hints.
pub fn distro_key() -> String {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/etc/os-release")
            .ok()
            .and_then(|s| {
                s.lines().find_map(|l| {
                    let v = l.strip_prefix("ID=")?.trim().trim_matches('"').to_string();
                    Some(v)
                })
            })
            .unwrap_or_else(|| "unknown".into())
    }
    #[cfg(not(target_os = "linux"))]
    {
        "development".into()
    }
}

fn status_code(status: JobStatus) -> &'static str {
    match status {
        JobStatus::Queued => "QUEUED",
        JobStatus::Running => "RUNNING",
        JobStatus::Succeeded => "SUCCEEDED",
        JobStatus::Failed => "FAILED",
        JobStatus::Cancelled => "CANCELLED",
    }
}

fn distro_name() -> String {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/etc/os-release")
            .ok()
            .and_then(|s| {
                s.lines().find_map(|l| {
                    l.strip_prefix("PRETTY_NAME=")
                        .map(|v| v.trim_matches('"').to_string())
                })
            })
            .unwrap_or_else(|| "Linux".into())
    }
    #[cfg(not(target_os = "linux"))]
    {
        format!("{} (development host)", std::env::consts::OS)
    }
}

fn uptime_seconds() -> u64 {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/uptime")
            .ok()
            .and_then(|s| {
                s.split_whitespace()
                    .next()
                    .and_then(|v| v.split('.').next())
                    .and_then(|v| v.parse::<u64>().ok())
            })
            .unwrap_or(0)
    }
    #[cfg(not(target_os = "linux"))]
    {
        0
    }
}

fn kernel_release() -> String {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/sys/kernel/osrelease")
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "unknown".into())
    }
    #[cfg(not(target_os = "linux"))]
    {
        "development host".into()
    }
}

/// Flip a unit's active state in the fallback list (tests use it to make a
/// shares plan stale between plan and apply).
pub fn set_unit_active(state: &AppState, name: &str, active: bool) {
    let mut units = state.units.write().unwrap();
    if let Some(unit) = units.iter_mut().find(|u| u.name == name) {
        unit.active_state = if active {
            "active".into()
        } else {
            "inactive".into()
        };
        unit.sub_state = if active {
            "running".into()
        } else {
            "dead".into()
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A manifest module with passing conditions lands as Active; a missing
    /// path leaves it Unavailable with a reason naming the path.
    #[tokio::test]
    async fn manifest_modules_are_discovered_from_dir() {
        let dir = tempfile::tempdir().unwrap();
        let module_dir = dir.path().join("hello");
        std::fs::create_dir_all(&module_dir).unwrap();
        std::fs::write(
            module_dir.join("manifest.toml"),
            r#"
id = "hello"
version = "0.1.0"
api_version = 1
name = { zh = "你好", en = "Hello" }
providers = ["builtin"]

[[conditions]]
path_exists = "/nonexistent/path/for/test"
"#,
        )
        .unwrap();

        let db_path = dir.path().join("nastra.db");
        let db = nastra_core::db::Db::open(&db_path).await.unwrap();
        db.migrate().await.unwrap();
        let state = AppState::open_for_tests(db).await.unwrap();
        let module_root = dir.path().to_path_buf();
        state.load_module_manifests_from(&module_root);

        let modules = state.modules.read().unwrap();
        let hello = modules.get("hello").expect("manifest module discovered");
        assert_eq!(hello.state, ModuleState::Unavailable);
        assert_eq!(hello.name.en, "Hello");
        assert!(
            hello
                .reason
                .as_deref()
                .unwrap_or_default()
                .contains("/nonexistent/path/for/test"),
            "reason names the missing path: {:?}",
            hello.reason
        );
        // Built-in modules keep their seeded state.
        assert!(modules.contains_key("settings"));
    }

    /// Broken manifests are skipped, not fatal.
    #[tokio::test]
    async fn broken_manifest_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let module_dir = dir.path().join("broken");
        std::fs::create_dir_all(&module_dir).unwrap();
        std::fs::write(module_dir.join("manifest.toml"), "not = valid toml [[[(").unwrap();

        let db_path = dir.path().join("nastra.db");
        let db = nastra_core::db::Db::open(&db_path).await.unwrap();
        db.migrate().await.unwrap();
        let state = AppState::open_for_tests(db).await.unwrap();
        let module_root = dir.path().to_path_buf();
        state.load_module_manifests_from(&module_root);

        let modules = state.modules.read().unwrap();
        assert!(!modules.contains_key("broken"));
        assert!(modules.contains_key("settings"), "desktop still boots");
    }
}
