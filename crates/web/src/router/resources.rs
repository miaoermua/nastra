//! Resource snapshot route (`docs/api.md`, "资源快照").
//!
//! `GET /api/v1/system/resources` returns one sampled snapshot: CPU, memory
//! (including cache / buffers / free breakdown), load average, network and
//! per-disk I/O statistics, plus the process table. The resource monitor polls
//! it every two seconds. Sampling uses `sysinfo` for CPU/processes/memory
//! (which reads `/proc` and cgroup stats on Linux) and reads `/proc/meminfo`,
//! `/proc/diskstats`, `/proc/net/dev`, `/proc/mounts` and sysfs for the extra
//! breakdown; rates and busy percentages are deltas against the previous
//! sample, so the first call after start reports 0.

use axum::Router;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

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
    /// Best-effort package temperature in °C from sysfs hwmon / thermal zones.
    #[serde(default)]
    pub temperature_c: Option<f32>,
}

/// Kind of an active swap area reported by `/proc/swaps`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SwapKind {
    File,
    Partition,
    Zram,
    Other,
}

/// One active swap area from `/proc/swaps`, with optional zram compression
/// details from `/sys/block/<name>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwapDevice {
    pub name: String,
    pub kind: SwapKind,
    pub size_bytes: u64,
    pub used_bytes: u64,
    pub priority: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comp_algorithm: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orig_data_size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compressed_data_size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mem_used_total: Option<u64>,
}

/// Memory usage in bytes. `available_bytes` is what the kernel reports as
/// reclaimable, not `total - used`. `used_bytes` excludes reclaimable cache
/// and buffers so `used + buffers + cached + free` adds up to `total_bytes`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryUsage {
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub available_bytes: u64,
    pub free_bytes: u64,
    pub buffers_bytes: u64,
    pub cached_bytes: u64,
    pub swap_total_bytes: u64,
    pub swap_used_bytes: u64,
    #[serde(default)]
    pub swap_devices: Vec<SwapDevice>,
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

/// Aggregate network throughput (loopback and container bridges excluded).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NetworkUsage {
    pub rx_bytes_per_sec: f64,
    pub tx_bytes_per_sec: f64,
    pub rx_total_bytes: u64,
    pub tx_total_bytes: u64,
    #[serde(default)]
    pub interfaces: Vec<NetworkInterfaceUsage>,
}

/// Per-interface network counters behind the aggregate above.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NetworkInterfaceUsage {
    pub name: String,
    pub rx_bytes_per_sec: f64,
    pub tx_bytes_per_sec: f64,
    pub rx_total_bytes: u64,
    pub tx_total_bytes: u64,
}

/// Physical disk throughput and busy percentage for one disk.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiskUsage {
    pub name: String,
    pub model: String,
    pub size_bytes: u64,
    #[serde(default)]
    pub temperature_c: Option<f32>,
    pub busy_percent: f32,
    pub read_bytes_per_sec: f64,
    pub write_bytes_per_sec: f64,
    /// Mount points of this disk or its partitions (`/` means system disk).
    #[serde(default)]
    pub mountpoints: Vec<String>,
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
    pub network: NetworkUsage,
    pub disks: Vec<DiskUsage>,
}

/// Previous-sample counters kept in `AppState` so disk/network rates and disk
/// busy percentages are deltas between two polls.
#[derive(Default)]
pub struct ResourceIoState {
    last_at_ms: Option<u64>,
    disks: HashMap<String, DiskCounters>,
    net: HashMap<String, (u64, u64)>,
}

#[derive(Clone, Copy, Default)]
struct DiskCounters {
    read_bytes: u64,
    write_bytes: u64,
    io_ticks_ms: u64,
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

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// Sample the host once. Blocking; call through `spawn_blocking`.
fn sample(system: &mut sysinfo::System, io: &mut ResourceIoState) -> ResourcesSnapshot {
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

    let memory = read_memory_usage().unwrap_or_else(|| MemoryUsage {
        total_bytes: system.total_memory(),
        used_bytes: system.used_memory(),
        available_bytes: system.available_memory(),
        free_bytes: system.available_memory(),
        buffers_bytes: 0,
        cached_bytes: 0,
        swap_total_bytes: system.total_swap(),
        swap_used_bytes: system.used_swap(),
        swap_devices: Vec::new(),
    });

    let now_ms = now_millis();
    let dt_ms = io.last_at_ms.map(|prev| now_ms.saturating_sub(prev));
    io.last_at_ms = Some(now_ms);

    let disks = read_disks(io, dt_ms);
    let network = read_network(io, dt_ms);

    ResourcesSnapshot {
        timestamp: crate::router::now_seconds(),
        cpu: CpuUsage {
            total_percent,
            per_core,
            temperature_c: read_cpu_temperature(),
        },
        memory,
        load_average: [load.one, load.five, load.fifteen],
        process_count: processes.len(),
        processes,
        network,
        disks,
    }
}

// --- memory ----------------------------------------------------------------

fn read_memory_usage() -> Option<MemoryUsage> {
    let content = fs::read_to_string("/proc/meminfo").ok()?;
    if content.trim().is_empty() {
        return None;
    }
    let mut total = 0u64;
    let mut free = 0u64;
    let mut available = 0u64;
    let mut buffers = 0u64;
    let mut cached = 0u64;
    let mut sreclaimable = 0u64;
    let mut swap_total = 0u64;
    let mut swap_free = 0u64;
    let mut saw_available = false;

    for line in content.lines() {
        let mut parts = line.split_whitespace();
        let Some(key) = parts.next() else { continue };
        let Some(value) = parts.next().and_then(|v| v.parse::<u64>().ok()) else {
            continue;
        };
        let bytes = value.saturating_mul(1024);
        match key {
            "MemTotal:" => total = bytes,
            "MemFree:" => free = bytes,
            "MemAvailable:" => {
                available = bytes;
                saw_available = true;
            }
            "Buffers:" => buffers = bytes,
            "Cached:" => cached = bytes,
            "SReclaimable:" => sreclaimable = bytes,
            "SwapTotal:" => swap_total = bytes,
            "SwapFree:" => swap_free = bytes,
            _ => {}
        }
    }
    if total == 0 {
        return None;
    }
    // Reclaimable slab counts as page cache for the breakdown so that
    // used + buffers + cached + free stays equal to total.
    let cached = cached.saturating_add(sreclaimable);
    let used = total.saturating_sub(free.saturating_add(buffers).saturating_add(cached));
    let available = if saw_available {
        available
    } else {
        free.saturating_add(buffers).saturating_add(cached)
    };
    Some(MemoryUsage {
        total_bytes: total,
        used_bytes: used,
        available_bytes: available,
        free_bytes: free,
        buffers_bytes: buffers,
        cached_bytes: cached,
        swap_total_bytes: swap_total,
        swap_used_bytes: swap_total.saturating_sub(swap_free),
        swap_devices: read_swap_devices(),
    })
}

// --- swap devices ----------------------------------------------------------

fn read_sysfs_u64(path: &Path) -> Option<u64> {
    read_sysfs_trim(path).and_then(|value| value.parse::<u64>().ok())
}

/// `comp_algorithm` lists available algorithms with the active one in brackets,
/// for example `lzo-rle [lz4] zstd`.
fn read_comp_algorithm(path: &Path) -> Option<String> {
    let raw = read_sysfs_trim(path)?;
    let start = raw.find('[')? + 1;
    let end = raw[start..].find(']')? + start;
    let value = raw[start..end].trim();
    (!value.is_empty()).then(|| value.to_string())
}

/// Parse `/proc/swaps` (Filename, Type, Size, Used, Priority; sizes in KiB)
/// and enrich zram devices with their compression details from sysfs.
fn parse_swap_devices(content: &str, sys_block: &Path) -> Vec<SwapDevice> {
    let mut devices = Vec::new();
    for line in content.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 5 {
            continue;
        }
        let (Ok(size_kb), Ok(used_kb), Ok(priority)) = (
            fields[2].parse::<u64>(),
            fields[3].parse::<u64>(),
            fields[4].parse::<i32>(),
        ) else {
            continue;
        };
        let name = fields[0].to_string();
        let base = name.rsplit('/').next().unwrap_or(&name);
        let zram_dir = sys_block.join(base);
        let kind = if base.starts_with("zram") || zram_dir.join("comp_algorithm").exists() {
            SwapKind::Zram
        } else {
            match fields[1] {
                "file" => SwapKind::File,
                "partition" => SwapKind::Partition,
                _ => SwapKind::Other,
            }
        };
        let (comp_algorithm, orig_data_size, compressed_data_size, mem_used_total) =
            if kind == SwapKind::Zram {
                (
                    read_comp_algorithm(&zram_dir.join("comp_algorithm")),
                    read_sysfs_u64(&zram_dir.join("orig_data_size")),
                    read_sysfs_u64(&zram_dir.join("compr_data_size")),
                    read_sysfs_u64(&zram_dir.join("mem_used_total")),
                )
            } else {
                (None, None, None, None)
            };
        devices.push(SwapDevice {
            name,
            kind,
            size_bytes: size_kb.saturating_mul(1024),
            used_bytes: used_kb.saturating_mul(1024),
            priority,
            comp_algorithm,
            orig_data_size,
            compressed_data_size,
            mem_used_total,
        });
    }
    devices
}

fn read_swap_devices() -> Vec<SwapDevice> {
    let Ok(content) = fs::read_to_string("/proc/swaps") else {
        return Vec::new();
    };
    parse_swap_devices(&content, Path::new("/sys/block"))
}

// --- temperatures ----------------------------------------------------------

fn read_hwmon_temp(dir: &Path) -> Option<f32> {
    let entries = fs::read_dir(dir).ok()?;
    let mut best: Option<f32> = None;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !(name.starts_with("temp") && name.ends_with("_input")) {
            continue;
        }
        let Ok(raw) = fs::read_to_string(entry.path()) else {
            continue;
        };
        let Ok(milli) = raw.trim().parse::<f32>() else {
            continue;
        };
        let celsius = milli / 1000.0;
        if (0.0..=150.0).contains(&celsius) {
            best = Some(best.map_or(celsius, |current: f32| current.max(celsius)));
        }
    }
    best
}

fn cpu_hwmon_name(name: &str) -> bool {
    matches!(
        name,
        "coretemp"
            | "k10temp"
            | "zenpower"
            | "cpu_thermal"
            | "soc_thermal"
            | "x86_pkg_temp"
            | "cpu-thermal"
            | "acpitz"
    )
}

fn read_cpu_temperature() -> Option<f32> {
    let mut best: Option<f32> = None;
    if let Ok(entries) = fs::read_dir("/sys/class/hwmon") {
        for entry in entries.flatten() {
            let dir = entry.path();
            let name = fs::read_to_string(dir.join("name"))
                .unwrap_or_default()
                .trim()
                .to_lowercase();
            if !cpu_hwmon_name(&name) {
                continue;
            }
            if let Some(temp) = read_hwmon_temp(&dir) {
                best = Some(best.map_or(temp, |current: f32| current.max(temp)));
            }
        }
    }
    if best.is_some() {
        return best;
    }
    // Fallback: thermal zones whose type looks CPU related.
    if let Ok(entries) = fs::read_dir("/sys/class/thermal") {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if !name.starts_with("thermal_zone") {
                continue;
            }
            let dir = entry.path();
            let zone_type = fs::read_to_string(dir.join("type"))
                .unwrap_or_default()
                .trim()
                .to_lowercase();
            if !(zone_type.contains("cpu")
                || zone_type.contains("pkg")
                || zone_type.contains("soc")
                || zone_type.contains("x86"))
            {
                continue;
            }
            let Ok(raw) = fs::read_to_string(dir.join("temp")) else {
                continue;
            };
            let Ok(milli) = raw.trim().parse::<f32>() else {
                continue;
            };
            let celsius = milli / 1000.0;
            if (0.0..=150.0).contains(&celsius) {
                best = Some(best.map_or(celsius, |current: f32| current.max(celsius)));
            }
        }
    }
    best
}

fn read_disk_temperature(name: &str) -> Option<f32> {
    let disk_device =
        fs::canonicalize(PathBuf::from("/sys/block").join(name).join("device")).ok()?;
    let entries = fs::read_dir("/sys/class/hwmon").ok()?;
    for entry in entries.flatten() {
        let dir = entry.path();
        let device_ok = fs::canonicalize(dir.join("device"))
            .map(|dev| {
                dev == disk_device || disk_device.starts_with(&dev) || dev.starts_with(&disk_device)
            })
            .unwrap_or(false);
        let dir_ok = fs::canonicalize(&dir)
            .map(|d| d.starts_with(&disk_device))
            .unwrap_or(false);
        if device_ok || dir_ok {
            if let Some(temp) = read_hwmon_temp(&dir) {
                return Some(temp);
            }
        }
    }
    None
}

// --- disks -----------------------------------------------------------------

fn is_physical_disk(name: &str) -> bool {
    const EXCLUDED: [&str; 9] = ["loop", "ram", "zram", "sr", "fd", "dm-", "md", "nbd", "zd"];
    if EXCLUDED.iter().any(|prefix| name.starts_with(prefix)) {
        return false;
    }
    name.starts_with("sd")
        || name.starts_with("hd")
        || name.starts_with("vd")
        || name.starts_with("xvd")
        || name.starts_with("nvme")
        || name.starts_with("mmcblk")
}

fn read_diskstats() -> HashMap<String, DiskCounters> {
    let mut map = HashMap::new();
    let Ok(content) = fs::read_to_string("/proc/diskstats") else {
        return map;
    };
    for line in content.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 13 {
            continue;
        }
        let name = fields[2].to_string();
        if !is_physical_disk(&name) {
            continue;
        }
        let sectors_read: u64 = fields[5].parse().unwrap_or(0);
        let sectors_written: u64 = fields[9].parse().unwrap_or(0);
        let io_ticks_ms: u64 = fields[12].parse().unwrap_or(0);
        map.insert(
            name,
            DiskCounters {
                read_bytes: sectors_read.saturating_mul(512),
                write_bytes: sectors_written.saturating_mul(512),
                io_ticks_ms,
            },
        );
    }
    map
}

fn unescape_mount(value: &str) -> String {
    value
        .replace("\\040", " ")
        .replace("\\011", "\t")
        .replace("\\012", "\n")
        .replace("\\134", "\\")
}

fn device_belongs_to_disk(device: &str, disk: &str) -> bool {
    let base = device.strip_prefix("/dev/").unwrap_or(device);
    let base = base.rsplit('/').next().unwrap_or(base);
    if base == disk {
        return true;
    }
    let Some(rest) = base.strip_prefix(disk) else {
        return false;
    };
    if rest.is_empty() {
        return true;
    }
    if let Some(num) = rest.strip_prefix('p') {
        return !num.is_empty() && num.chars().all(|c| c.is_ascii_digit());
    }
    rest.chars().all(|c| c.is_ascii_digit())
}

fn disk_mountpoints(disk: &str) -> Vec<String> {
    let mut mounts = Vec::new();
    let Ok(content) = fs::read_to_string("/proc/mounts") else {
        return mounts;
    };
    for line in content.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 2 {
            continue;
        }
        if device_belongs_to_disk(fields[0], disk) {
            let mountpoint = unescape_mount(fields[1]);
            if !mounts.contains(&mountpoint) {
                mounts.push(mountpoint);
            }
        }
    }
    mounts.sort();
    mounts
}

fn read_sysfs_trim(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn read_disks(io: &mut ResourceIoState, dt_ms: Option<u64>) -> Vec<DiskUsage> {
    let counters = read_diskstats();
    let mut disks = Vec::new();
    let Ok(entries) = fs::read_dir("/sys/block") else {
        return disks;
    };
    let dt_sec = dt_ms.map(|ms| ms as f64 / 1000.0).filter(|s| *s > 0.0);
    let mut current_names = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !is_physical_disk(&name) {
            continue;
        }
        let Ok(size_sectors) = fs::read_to_string(entry.path().join("size")) else {
            continue;
        };
        let size_bytes = size_sectors
            .trim()
            .parse::<u64>()
            .unwrap_or(0)
            .saturating_mul(512);
        if size_bytes == 0 {
            continue;
        }
        current_names.push(name.clone());
        let model =
            read_sysfs_trim(&entry.path().join("device/model")).unwrap_or_else(|| name.clone());
        let curr = counters.get(&name).copied().unwrap_or_default();
        let prev = io.disks.get(&name).copied();
        let (read_bps, write_bps, busy_percent) = match (prev, dt_ms, dt_sec) {
            (Some(prev), Some(dt_ms), Some(dt_sec)) if dt_ms > 0 => {
                let read = curr.read_bytes.saturating_sub(prev.read_bytes) as f64 / dt_sec;
                let write = curr.write_bytes.saturating_sub(prev.write_bytes) as f64 / dt_sec;
                let busy = (curr.io_ticks_ms.saturating_sub(prev.io_ticks_ms) as f64 / dt_ms as f64
                    * 100.0)
                    .clamp(0.0, 100.0) as f32;
                (read, write, busy)
            }
            _ => (0.0, 0.0, 0.0),
        };
        io.disks.insert(name.clone(), curr);
        disks.push(DiskUsage {
            temperature_c: read_disk_temperature(&name),
            name: name.clone(),
            model,
            size_bytes,
            busy_percent,
            read_bytes_per_sec: read_bps,
            write_bytes_per_sec: write_bps,
            mountpoints: disk_mountpoints(&name),
        });
    }
    io.disks.retain(|name, _| current_names.contains(name));
    disks.sort_by(|a, b| a.name.cmp(&b.name));
    disks
}

// --- network ---------------------------------------------------------------

fn is_aggregate_interface(name: &str) -> bool {
    if name == "lo" {
        return false;
    }
    const VIRTUAL: [&str; 6] = ["veth", "docker", "br-", "virbr", "tun", "tap"];
    !VIRTUAL.iter().any(|prefix| name.starts_with(prefix))
}

fn read_network(io: &mut ResourceIoState, dt_ms: Option<u64>) -> NetworkUsage {
    let dt_sec = dt_ms.map(|ms| ms as f64 / 1000.0).filter(|s| *s > 0.0);
    let mut interfaces = Vec::new();
    let mut next_net = HashMap::new();
    let mut rx_total = 0u64;
    let mut tx_total = 0u64;
    let mut rx_rate = 0.0f64;
    let mut tx_rate = 0.0f64;

    if let Ok(content) = fs::read_to_string("/proc/net/dev") {
        for line in content.lines().skip(2) {
            let Some((name, rest)) = line.split_once(':') else {
                continue;
            };
            let name = name.trim().to_string();
            if !is_aggregate_interface(&name) {
                continue;
            }
            let fields: Vec<&str> = rest.split_whitespace().collect();
            if fields.len() < 9 {
                continue;
            }
            let rx_bytes: u64 = fields[0].parse().unwrap_or(0);
            let tx_bytes: u64 = fields[8].parse().unwrap_or(0);
            let prev = io.net.get(&name).copied();
            let (rx_bps, tx_bps) = match (prev, dt_sec) {
                (Some((prev_rx, prev_tx)), Some(dt_sec)) => (
                    rx_bytes.saturating_sub(prev_rx) as f64 / dt_sec,
                    tx_bytes.saturating_sub(prev_tx) as f64 / dt_sec,
                ),
                _ => (0.0, 0.0),
            };
            next_net.insert(name.clone(), (rx_bytes, tx_bytes));
            rx_total = rx_total.saturating_add(rx_bytes);
            tx_total = tx_total.saturating_add(tx_bytes);
            rx_rate += rx_bps;
            tx_rate += tx_bps;
            interfaces.push(NetworkInterfaceUsage {
                name,
                rx_bytes_per_sec: rx_bps,
                tx_bytes_per_sec: tx_bps,
                rx_total_bytes: rx_bytes,
                tx_total_bytes: tx_bytes,
            });
        }
    }
    io.net = next_net;
    interfaces.sort_by(|a, b| {
        let a_total = a.rx_bytes_per_sec + a.tx_bytes_per_sec;
        let b_total = b.rx_bytes_per_sec + b.tx_bytes_per_sec;
        b_total
            .partial_cmp(&a_total)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.name.cmp(&b.name))
    });
    NetworkUsage {
        rx_bytes_per_sec: rx_rate,
        tx_bytes_per_sec: tx_rate,
        rx_total_bytes: rx_total,
        tx_total_bytes: tx_total,
        interfaces,
    }
}

/// `GET /api/v1/system/resources`
pub(crate) async fn snapshot(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = authorize(&headers, &state, PERM_RESOURCES_READ).await {
        return resp;
    }
    let sys: Arc<std::sync::Mutex<sysinfo::System>> = Arc::clone(&state.sys);
    let io: Arc<std::sync::Mutex<ResourceIoState>> = Arc::clone(&state.resource_io);
    let snapshot = match tokio::task::spawn_blocking(move || {
        let mut system = sys.lock().unwrap_or_else(|e| e.into_inner());
        let mut io = io.lock().unwrap_or_else(|e| e.into_inner());
        sample(&mut system, &mut io)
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
    use std::fs;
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
    fn disk_name_matching_and_unescape() {
        assert!(device_belongs_to_disk("/dev/sda1", "sda"));
        assert!(device_belongs_to_disk("/dev/sda", "sda"));
        assert!(device_belongs_to_disk("/dev/nvme0n1p2", "nvme0n1"));
        assert!(device_belongs_to_disk("/dev/vda1", "vda"));
        assert!(!device_belongs_to_disk("/dev/sdb1", "sda"));
        assert_eq!(unescape_mount("/mnt/My\\040Disk"), "/mnt/My Disk");
        assert!(is_physical_disk("sda"));
        assert!(is_physical_disk("nvme0n1"));
        assert!(!is_physical_disk("loop0"));
        assert!(!is_physical_disk("dm-0"));
        assert!(!is_aggregate_interface("lo"));
        assert!(!is_aggregate_interface("veth1a2b"));
        assert!(is_aggregate_interface("eth0"));
    }

    #[test]
    fn sample_reports_this_process_and_positive_memory() {
        let mut system = sysinfo::System::new();
        let mut io = ResourceIoState::default();
        let snap = sample(&mut system, &mut io);
        assert!(snap.timestamp > 0);
        assert!(snap.memory.total_bytes > 0);
        assert!(snap.memory.used_bytes <= snap.memory.total_bytes);
        assert!(snap.process_count > 0);
        assert_eq!(snap.process_count, snap.processes.len());
        assert!(snap.cpu.per_core.len() == system.cpus().len().max(snap.cpu.per_core.len()));
        let me = std::process::id();
        assert!(
            snap.processes.iter().any(|p| p.pid == me),
            "current process missing from snapshot"
        );
        assert!(snap.processes.iter().all(|p| p.state.len() == 1));
    }

    #[test]
    fn memory_breakdown_adds_up_to_total() {
        if let Some(memory) = read_memory_usage() {
            let sum = memory
                .used_bytes
                .saturating_add(memory.free_bytes)
                .saturating_add(memory.buffers_bytes)
                .saturating_add(memory.cached_bytes);
            assert_eq!(sum, memory.total_bytes);
            assert!(memory.available_bytes <= memory.total_bytes);
        }
    }

    #[test]
    fn snapshot_serializes_the_documented_fields() {
        let snap = ResourcesSnapshot {
            timestamp: 1_798_700_000,
            cpu: CpuUsage {
                total_percent: 12.5,
                per_core: vec![10.0, 15.0],
                temperature_c: Some(45.0),
            },
            memory: MemoryUsage {
                total_bytes: 16,
                used_bytes: 4,
                available_bytes: 12,
                free_bytes: 6,
                buffers_bytes: 2,
                cached_bytes: 4,
                swap_total_bytes: 0,
                swap_used_bytes: 0,
                swap_devices: vec![SwapDevice {
                    name: "/swapfile".into(),
                    kind: SwapKind::File,
                    size_bytes: 2 * 1024 * 1024 * 1024,
                    used_bytes: 512 * 1024 * 1024,
                    priority: -2,
                    comp_algorithm: None,
                    orig_data_size: None,
                    compressed_data_size: None,
                    mem_used_total: None,
                }],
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
            network: NetworkUsage {
                rx_bytes_per_sec: 60.0,
                tx_bytes_per_sec: 0.0,
                rx_total_bytes: 1000,
                tx_total_bytes: 500,
                interfaces: vec![NetworkInterfaceUsage {
                    name: "eth0".into(),
                    rx_bytes_per_sec: 60.0,
                    tx_bytes_per_sec: 0.0,
                    rx_total_bytes: 1000,
                    tx_total_bytes: 500,
                }],
            },
            disks: vec![DiskUsage {
                name: "sda".into(),
                model: "Test Disk".into(),
                size_bytes: 32 * 1024 * 1024 * 1024,
                temperature_c: None,
                busy_percent: 3.0,
                read_bytes_per_sec: 0.0,
                write_bytes_per_sec: 0.0,
                mountpoints: vec!["/".into()],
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
            "network",
            "disks",
        ] {
            assert!(value.get(key).is_some(), "missing {key}");
        }
        assert_eq!(value["processes"][0]["pid"], 1);
        assert_eq!(value["cpu"]["per_core"][1], 15.0);
        assert_eq!(value["memory"]["cached_bytes"], 4);
        assert_eq!(value["network"]["interfaces"][0]["name"], "eth0");
        assert_eq!(value["disks"][0]["busy_percent"], 3.0);
        assert_eq!(value["memory"]["swap_devices"][0]["kind"], "file");
        assert_eq!(value["memory"]["swap_devices"][0]["priority"], -2);
    }

    #[test]
    fn parses_swap_devices_with_zram_compression_details() {
        let dir = std::env::temp_dir().join(format!("nastra-swap-test-{}", std::process::id()));
        let zram = dir.join("block/zram0");
        fs::create_dir_all(&zram).unwrap();
        fs::write(zram.join("comp_algorithm"), "lzo-rle [lz4] zstd\n").unwrap();
        fs::write(zram.join("orig_data_size"), "4096\n").unwrap();
        fs::write(zram.join("compr_data_size"), "1024\n").unwrap();
        fs::write(zram.join("mem_used_total"), "2048\n").unwrap();

        let proc_swaps = concat!(
            "Filename\t\t\t\tType\t\tSize\tUsed\tPriority\n",
            "/swapfile                               file\t\t204800\t1024\t-2\n",
            "/dev/sda2                               partition\t102400\t0\t-3\n",
            "/dev/zram0                              partition\t51200\t512\t5\n",
        );
        let devices = parse_swap_devices(proc_swaps, &dir.join("block"));
        fs::remove_dir_all(&dir).unwrap();

        assert_eq!(devices.len(), 3);
        assert_eq!(devices[0].kind, SwapKind::File);
        assert_eq!(devices[0].name, "/swapfile");
        assert_eq!(devices[0].size_bytes, 204800 * 1024);
        assert_eq!(devices[0].used_bytes, 1024 * 1024);
        assert_eq!(devices[0].priority, -2);
        assert_eq!(devices[0].comp_algorithm, None);

        assert_eq!(devices[1].kind, SwapKind::Partition);
        assert_eq!(devices[1].used_bytes, 0);

        assert_eq!(devices[2].kind, SwapKind::Zram);
        assert_eq!(devices[2].priority, 5);
        assert_eq!(devices[2].comp_algorithm.as_deref(), Some("lz4"));
        assert_eq!(devices[2].orig_data_size, Some(4096));
        assert_eq!(devices[2].compressed_data_size, Some(1024));
        assert_eq!(devices[2].mem_used_total, Some(2048));
    }
}
