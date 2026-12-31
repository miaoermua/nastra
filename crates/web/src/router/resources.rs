//! Resource snapshot route (`docs/api.md`, "资源快照").
//!
//! `GET /api/v1/system/resources` returns one sampled snapshot: CPU, memory,
//! load average and the process table. The resource monitor polls it every
//! two seconds. Sampling uses `sysinfo` (which reads `/proc` and cgroup stats
//! on Linux, Mach APIs on macOS); CPU percentages are a delta against the
//! previous sample, so the first call after start reports 0 %.

use axum::Router;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

use crate::router::{PERM_RESOURCES_READ, authorize};
use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/v1/system/resources", get(snapshot))
}

/// CPU usage of one sampling tick, 0-100 per entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CpuUsage {
    pub total_percent: f32,
    pub per_core: Vec<f32>,
}

/// Memory usage in bytes; `available_bytes` is what the kernel reports as
/// reclaimable, not `total - used`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryUsage {
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub available_bytes: u64,
    pub swap_total_bytes: u64,
    pub swap_used_bytes: u64,
}

/// One process row in the snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResourceProcess {
    pub pid: u32,
    pub ppid: u32,
    pub name: String,
    pub user: String,
    pub cpu_percent: f32,
    pub memory_bytes: u64,
    pub state: String,
}

/// `GET /api/v1/system/resources` response body.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResourcesSnapshot {
    pub timestamp: u64,
    pub cpu: CpuUsage,
    pub memory: MemoryUsage,
    pub load_average: [f64; 3],
    pub process_count: usize,
    pub processes: Vec<ResourceProcess>,
}

/// Single-letter process state per `ps`/`/proc/<pid>/stat`, matching the
/// `state` field in `docs/api.md`.
pub fn state_letter(status: sysinfo::ProcessStatus) -> &'static str {
    use sysinfo::ProcessStatus;
    match status {
        ProcessStatus::Run => "R",
        ProcessStatus::Sleep => "S",
        ProcessStatus::Idle => "I",
        ProcessStatus::Stop => "T",
        ProcessStatus::Zombie => "Z",
        ProcessStatus::Dead => "X",
        ProcessStatus::Tracing => "t",
        ProcessStatus::UninterruptibleDiskSleep => "D",
        ProcessStatus::Wakekill | ProcessStatus::Waking | ProcessStatus::Parked => "S",
        ProcessStatus::LockBlocked => "D",
        ProcessStatus::Unknown(_) => "?",
    }
}

/// Sample the host once. Blocking; call through `spawn_blocking`.
fn sample(system: &mut sysinfo::System) -> ResourcesSnapshot {
    system.refresh_cpu_usage();
    system.refresh_memory();
    system.refresh_processes(sysinfo::ProcessesToUpdate::All);

    let cpus = system.cpus();
    let per_core: Vec<f32> = cpus.iter().map(|cpu| cpu.cpu_usage()).collect();
    let total_percent = system.global_cpu_usage();
    let load = sysinfo::System::load_average();
    let users = sysinfo::Users::new_with_refreshed_list();
    let mut processes: Vec<ResourceProcess> = system
        .processes()
        .values()
        .map(|process| {
            let user = process
                .user_id()
                .and_then(|uid| users.get_user_by_id(uid))
                .map(|u| u.name().to_string())
                .unwrap_or_else(|| "unknown".into());
            ResourceProcess {
                pid: process.pid().as_u32(),
                ppid: process.parent().map(|p| p.as_u32()).unwrap_or(0),
                name: process.name().to_string_lossy().into_owned(),
                user,
                cpu_percent: process.cpu_usage(),
                memory_bytes: process.memory(),
                state: state_letter(process.status()).to_string(),
            }
        })
        .collect();
    processes.sort_by_key(|p| p.pid);

    ResourcesSnapshot {
        timestamp: crate::router::now_seconds(),
        cpu: CpuUsage {
            total_percent,
            per_core,
        },
        memory: MemoryUsage {
            total_bytes: system.total_memory(),
            used_bytes: system.used_memory(),
            available_bytes: system.available_memory(),
            swap_total_bytes: system.total_swap(),
            swap_used_bytes: system.used_swap(),
        },
        load_average: [load.one, load.five, load.fifteen],
        process_count: processes.len(),
        processes,
    }
}

/// `GET /api/v1/system/resources`
pub(crate) async fn snapshot(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = authorize(&headers, &state, PERM_RESOURCES_READ).await {
        return resp;
    }
    let sys: Arc<std::sync::Mutex<sysinfo::System>> = Arc::clone(&state.sys);
    let snapshot = match tokio::task::spawn_blocking(move || {
        let mut system = sys.lock().unwrap_or_else(|e| e.into_inner());
        sample(&mut system)
    })
    .await
    {
        Ok(snapshot) => snapshot,
        Err(e) => {
            tracing::warn!(error = %e, "resource sampling task failed");
            return crate::err(
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                nastra_protocol::ErrorCode::Internal,
                "resource sampling failed",
            );
        }
    };
    axum::Json(snapshot).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use sysinfo::ProcessStatus;

    #[test]
    fn process_states_map_to_ps_letters() {
        assert_eq!(state_letter(ProcessStatus::Run), "R");
        assert_eq!(state_letter(ProcessStatus::Sleep), "S");
        assert_eq!(state_letter(ProcessStatus::Zombie), "Z");
        assert_eq!(state_letter(ProcessStatus::Stop), "T");
        assert_eq!(state_letter(ProcessStatus::Dead), "X");
        assert_eq!(state_letter(ProcessStatus::Unknown(42)), "?");
    }

    #[test]
    fn sample_reports_this_process_and_positive_memory() {
        let mut system = sysinfo::System::new();
        let snap = sample(&mut system);
        assert!(snap.timestamp > 0);
        assert!(snap.memory.total_bytes > 0);
        assert!(snap.process_count > 0);
        assert_eq!(snap.process_count, snap.processes.len());
        let me = std::process::id();
        assert!(
            snap.processes.iter().any(|p| p.pid == me),
            "current process missing from snapshot"
        );
        assert!(snap.processes.iter().all(|p| p.state.len() == 1));
        assert_eq!(
            snap.cpu.per_core.len(),
            system.cpus().len().max(snap.cpu.per_core.len())
        );
    }

    #[test]
    fn snapshot_serializes_the_documented_fields() {
        let snap = ResourcesSnapshot {
            timestamp: 1_798_700_000,
            cpu: CpuUsage {
                total_percent: 12.5,
                per_core: vec![10.0, 15.0],
            },
            memory: MemoryUsage {
                total_bytes: 16,
                used_bytes: 4,
                available_bytes: 12,
                swap_total_bytes: 0,
                swap_used_bytes: 0,
            },
            load_average: [0.42, 0.31, 0.25],
            process_count: 1,
            processes: vec![ResourceProcess {
                pid: 1,
                ppid: 0,
                name: "systemd".into(),
                user: "root".into(),
                cpu_percent: 0.0,
                memory_bytes: 1024,
                state: "S".into(),
            }],
        };
        let value = serde_json::to_value(&snap).unwrap();
        for key in [
            "timestamp",
            "cpu",
            "memory",
            "load_average",
            "process_count",
            "processes",
        ] {
            assert!(value.get(key).is_some(), "missing {key}");
        }
        assert_eq!(value["processes"][0]["pid"], 1);
        assert_eq!(value["cpu"]["per_core"][1], 15.0);
    }
}
