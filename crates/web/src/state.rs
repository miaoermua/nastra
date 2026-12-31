//! In-memory state backing the v0.1 API skeleton.
//!
//! Turso persistence is deliberately deferred: the data layer will replace
//! these in-memory maps without changing the HTTP surface.

use nastra_core::{LoginLimiter, PlanStore, UserStore};
use nastra_protocol::{
    Event, Job, JobStatus, LocalizedName, LogEntry, LogQuery, ModuleState, ModuleSummary,
    ServiceUnit, SystemInfo,
};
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

#[derive(Debug, Clone)]
pub struct Session {
    pub username: String,
    pub csrf_token: String,
    pub created_at: u64,
}

/// Shared application state.
#[derive(Clone)]
pub struct AppState {
    pub users: UserStore,
    pub sessions: Arc<RwLock<HashMap<String, Session>>>,
    pub login_limiter: LoginLimiter,
    pub plans: Arc<Mutex<PlanStore>>,
    pub jobs: Arc<Mutex<HashMap<String, Job>>>,
    pub modules: Arc<RwLock<HashMap<String, ModuleSummary>>>,
    pub units: Arc<RwLock<Vec<ServiceUnit>>>,
    pub logs: Arc<RwLock<Vec<LogEntry>>>,
    pub events: broadcast::Sender<Event>,
    pub log_events: broadcast::Sender<Event>,
    pub init_code: String,
}

fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl AppState {
    /// Build an initial state with the built-in modules and a random
    /// first-boot initialization code (per `docs/security.md`, no default
    /// password). The code is logged to the local console by `main`.
    pub fn new() -> Self {
        let (events, _) = broadcast::channel(256);
        let (log_events, _) = broadcast::channel(1024);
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
                ModuleState::Unavailable,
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
        Self {
            users: UserStore::new(),
            sessions: Arc::new(RwLock::new(HashMap::new())),
            login_limiter: LoginLimiter::new(LOGIN_MAX_ATTEMPTS, LOGIN_WINDOW),
            plans: Arc::new(Mutex::new(PlanStore::new())),
            jobs: Arc::new(Mutex::new(HashMap::new())),
            modules: Arc::new(RwLock::new(modules)),
            units: Arc::new(RwLock::new(units)),
            logs: Arc::new(RwLock::new(logs)),
            events,
            log_events,
            init_code: uuid::Uuid::new_v4().simple().to_string(),
        }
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
            uptime_seconds: 0,
        }
    }

    pub fn create_session(&self, username: &str) -> (String, Session) {
        let session_id = uuid::Uuid::new_v4().simple().to_string();
        let csrf_token = uuid::Uuid::new_v4().simple().to_string();
        let session = Session {
            username: username.into(),
            csrf_token,
            created_at: now_seconds(),
        };
        self.sessions
            .write()
            .unwrap()
            .insert(session_id.clone(), session.clone());
        (session_id, session)
    }

    pub fn destroy_session(&self, session_id: &str) {
        self.sessions.write().unwrap().remove(session_id);
    }

    pub fn session(&self, session_id: &str) -> Option<Session> {
        self.sessions.read().unwrap().get(session_id).cloned()
    }

    pub fn emit_event(&self, event: Event) {
        let _ = self.events.send(event);
    }

    pub fn emit_log(&self, entry: LogEntry) {
        self.logs.write().unwrap().push(entry.clone());
        let _ = self.log_events.send(Event::LogEntry { entry });
    }

    pub fn query_logs(&self, query: &LogQuery) -> Vec<LogEntry> {
        let logs = self.logs.read().unwrap();
        logs.iter()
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

    pub fn create_job(&self, action: impl Into<String>, target: impl Into<String>) -> Job {
        let mut jobs = self.jobs.lock().unwrap();
        let id = format!("job-{}", uuid::Uuid::new_v4().simple());
        let job = Job {
            id: id.clone(),
            status: JobStatus::Queued,
            action: action.into(),
            target: target.into(),
            error: None,
            created_at: now_seconds(),
            finished_at: None,
        };
        jobs.insert(id, job.clone());
        self.emit_event(Event::JobProgress { job: job.clone() });
        job
    }

    /// Move a job to a terminal state and emit `job.finished`.
    pub fn finish_job(&self, id: &str, status: JobStatus, error: Option<String>) -> Option<Job> {
        let mut jobs = self.jobs.lock().unwrap();
        let job = jobs.get_mut(id)?;
        job.status = status;
        job.error = error;
        job.finished_at = Some(now_seconds());
        let finished = job.clone();
        drop(jobs);
        self.emit_event(Event::JobFinished {
            job: finished.clone(),
        });
        Some(finished)
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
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
