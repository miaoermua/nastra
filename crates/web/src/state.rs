//! Application state for `nastra-web`.
//!
//! Accounts, sessions, device tokens, jobs and module enable/disable intent
//! live in the Turso database through `nastra_core::db`. Units and logs come
//! from the real system backends (systemd D-Bus, journald); the seeded unit
//! list only remains as a fallback when no systemd bus is reachable
//! (development hosts and tests).

use crate::router::notifications::NotificationItem;
use base64::Engine;
#[cfg(target_os = "linux")]
use nastra_agent::backend::ZbusSystemdBackend;
use nastra_agent::backend::{MockBackend, SystemdBackend};
use nastra_core::db::{Db, DbError, JobRecord, SessionRecord};
use nastra_core::{LoginLimiter, PlanStore};
use nastra_protocol::{
    Event, Job, JobStatus, LocalizedName, LogEntry, LogQuery, ModuleState, ModuleSummary,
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

/// Shared systemd backend handle.
///
/// Linux production talks to the real systemd manager over one long-lived
/// D-Bus connection (reused by every request instead of reconnecting).
/// Development hosts and tests have no system bus, so they run against the
/// in-memory [`MockBackend`]; the seeded unit list mirrors its contents.
#[derive(Clone)]
pub enum SystemdHandle {
    /// Real systemd over the D-Bus system bus.
    #[cfg(target_os = "linux")]
    Real(Arc<ZbusSystemdBackend>),
    /// In-memory mock for development hosts and tests.
    Dev(Arc<MockBackend>),
}

impl SystemdHandle {
    /// Connect to the systemd bus on Linux; fall back to the mock backend
    /// everywhere else (and when the bus is unreachable at startup).
    pub async fn connect() -> Self {
        #[cfg(target_os = "linux")]
        match ZbusSystemdBackend::connect().await {
            Ok(backend) => return Self::Real(Arc::new(backend)),
            Err(e) => {
                tracing::warn!(error = %e, "system bus unavailable; using mock backend");
            }
        }
        Self::Dev(Arc::new(MockBackend::with_units([
            "nastra-agent.service",
            "ssh.service",
            "nginx.service",
        ])))
    }

    /// List all units, refreshing the seeded fallback list on success.
    pub async fn list_units(&self, fallback: &RwLock<Vec<ServiceUnit>>) -> Vec<ServiceUnit> {
        match self {
            #[cfg(target_os = "linux")]
            Self::Real(backend) => match backend.list_units().await {
                Ok(units) => {
                    *fallback.write().unwrap() = units.clone();
                    units
                }
                Err(e) => {
                    tracing::warn!(error = %e, "systemd ListUnits failed; serving seeded list");
                    fallback.read().unwrap().clone()
                }
            },
            Self::Dev(_) => fallback.read().unwrap().clone(),
        }
    }

    /// Read one unit, falling back to the seeded list off-Linux.
    pub async fn get_unit(
        &self,
        fallback: &RwLock<Vec<ServiceUnit>>,
        name: &str,
    ) -> Result<ServiceUnit, nastra_agent::backend::BackendError> {
        match self {
            #[cfg(target_os = "linux")]
            Self::Real(backend) => backend.get_unit_status(name).await,
            Self::Dev(_) => fallback
                .read()
                .unwrap()
                .iter()
                .find(|unit| unit.name == name)
                .cloned()
                .ok_or_else(|| {
                    nastra_agent::backend::BackendError::ServiceNotFound(name.to_string())
                }),
        }
    }

    /// Apply one whitelisted unit operation and refresh the fallback entry.
    pub async fn apply(
        &self,
        fallback: &RwLock<Vec<ServiceUnit>>,
        op: nastra_agent::backend::UnitOp,
        name: &str,
    ) -> Result<(), nastra_agent::backend::BackendError> {
        match self {
            #[cfg(target_os = "linux")]
            Self::Real(backend) => backend.apply(op, name).await,
            Self::Dev(mock) => {
                let result = SystemdBackend::apply(mock.as_ref(), op, name).await;
                if result.is_ok() {
                    if let Some(unit) = fallback
                        .write()
                        .unwrap()
                        .iter_mut()
                        .find(|u| u.name == name)
                    {
                        match op {
                            nastra_agent::backend::UnitOp::Start
                            | nastra_agent::backend::UnitOp::Restart => {
                                unit.active_state = "active".into();
                                unit.sub_state = "running".into();
                            }
                            nastra_agent::backend::UnitOp::Stop => {
                                unit.active_state = "inactive".into();
                                unit.sub_state = "dead".into();
                            }
                            nastra_agent::backend::UnitOp::Enable => unit.enabled = true,
                            nastra_agent::backend::UnitOp::Disable => unit.enabled = false,
                        }
                    }
                }
                result
            }
        }
    }
}

/// A live web session (never contains the raw session id).
#[derive(Debug, Clone)]
pub struct Session {
    pub username: String,
    pub csrf_token: String,
    pub expires_at: u64,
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
    pub init_code: String,
    /// Lazily started `journalctl -f` bridge feeding the log SSE stream.
    journal_follow: Arc<tokio::sync::OnceCell<()>>,
}

fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Hash a cookie secret before it touches the database.
fn hash_secret(secret: &str) -> String {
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
    /// Build state on top of an opened, migrated database: seeds the built-in
    /// module list, applies the stored enable/disable intent, and generates a
    /// random first-boot initialization code (per `docs/security.md`, no
    /// default password). The code is logged to the local console by `main`.
    pub async fn open(db: Db) -> Result<Self, DbError> {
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
        let logs = vec![
            Self::log(1, "ssh.service", 6, "Accepted connection"),
            Self::log(2, "nginx.service", 4, "worker starting"),
        ];
        let state = Self {
            db,
            systemd: SystemdHandle::connect().await,
            login_limiter: LoginLimiter::new(LOGIN_MAX_ATTEMPTS, LOGIN_WINDOW),
            plans: Arc::new(Mutex::new(PlanStore::new())),
            modules: Arc::new(RwLock::new(modules)),
            units: Arc::new(RwLock::new(units)),
            logs: Arc::new(RwLock::new(logs)),
            events,
            log_events,
            notification_events,
            sys: Arc::new(Mutex::new(system)),
            init_code: uuid::Uuid::new_v4().simple().to_string(),
            journal_follow: Arc::new(tokio::sync::OnceCell::new()),
        };
        state.load_module_intent().await?;
        Ok(state)
    }

    /// Apply the persisted module enable/disable intent (`settings` table) to
    /// the seeded module list.
    async fn load_module_intent(&self) -> Result<(), DbError> {
        let ids: Vec<String> = self.modules.read().unwrap().keys().cloned().collect();
        for id in ids {
            if let Some(enabled) = self.db.module_enabled(&id).await? {
                let mut modules = self.modules.write().unwrap();
                if let Some(module) = modules.get_mut(&id) {
                    if module.state != ModuleState::Unavailable {
                        module.state = if enabled {
                            ModuleState::Active
                        } else {
                            ModuleState::Disabled
                        };
                    }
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
    /// only its hash is stored.
    pub async fn create_session(&self, username: &str) -> Result<(String, Session), DbError> {
        let raw_id = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let csrf_token = uuid::Uuid::new_v4().simple().to_string();
        let created_at = now_seconds();
        let expires_at = created_at + SESSION_TTL.as_secs();
        self.db
            .create_session(&SessionRecord {
                id: hash_secret(&raw_id),
                username: username.into(),
                csrf_token: csrf_token.clone(),
                created_at,
                expires_at,
            })
            .await?;
        let session = Session {
            username: username.into(),
            csrf_token,
            expires_at,
        };
        Ok((raw_id, session))
    }

    pub async fn destroy_session(&self, raw_id: &str) -> Result<bool, DbError> {
        self.db.delete_session(&hash_secret(raw_id)).await
    }

    /// Look up a live session by the raw cookie value.
    pub async fn session(&self, raw_id: &str) -> Result<Option<Session>, DbError> {
        let record = self
            .db
            .session_by_id(&hash_secret(raw_id), now_seconds())
            .await?;
        Ok(record.map(|r| Session {
            username: r.username,
            csrf_token: r.csrf_token,
            expires_at: r.expires_at,
        }))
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
        if !nastra_agent::journald_available() {
            return;
        }
        let state = self.clone();
        let _ = self
            .journal_follow
            .get_or_init(|| async move {
                let (tx, mut rx) = tokio::sync::mpsc::channel::<LogEntry>(256);
                match nastra_agent::journald::follow(
                    &nastra_agent::journald::JournalQuery::default(),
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
        if nastra_agent::journald_available() {
            let jq = nastra_agent::journald::JournalQuery {
                unit: query.unit.clone(),
                kernel: query.kernel,
                priority: query.priority,
                since: query.since,
                until: None,
            };
            match nastra_agent::journald::query(&jq).await {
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
                if let Some(unit) = &query.unit {
                    if &e.unit != unit {
                        return false;
                    }
                }
                if query.kernel && e.unit != "kernel" {
                    return false;
                }
                if let Some(max_priority) = query.priority {
                    if e.priority > max_priority {
                        return false;
                    }
                }
                if let Some(since) = query.since {
                    if e.timestamp < since {
                        return false;
                    }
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
