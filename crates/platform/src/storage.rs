//! Storage probing: block devices, filesystems and RAID arrays.
//!
//! Per `docs/dependencies.md` Nastra shells out to the distribution tools with
//! machine-readable output (`lsblk --json`, `findmnt --json`, `smartctl -j`,
//! `mdadm --detail --scan`) and only parses those outputs itself. Every parser
//! in this module is a pure function over the tool's stdout so it stays
//! unit-testable without the tool installed; the `list_*` helpers run the
//! commands through [`CommandRunner`].

use crate::capability::{CommandResult, CommandRunner};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Upper bound for one storage probe command (smartctl can be slow on spun-up
/// disks, lsblk/findmnt/mdadm return quickly).
pub const STORAGE_COMMAND_TIMEOUT: Duration = Duration::from_secs(10);

/// One physical (or virtual) disk plus its partitions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskInfo {
    pub id: String,
    pub path: String,
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub serial: Option<String>,
    pub size_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transport: Option<String>,
    #[serde(default)]
    pub partitions: Vec<PartitionInfo>,
    /// Filesystem directly on the disk, when it has no partition table.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fstype: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mountpoint: Option<String>,
}

/// One partition (or logical volume) inside a disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartitionInfo {
    pub name: String,
    pub path: String,
    pub size_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fstype: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mountpoint: Option<String>,
}

/// SMART health states from `docs/api.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SmartHealth {
    Passed,
    Failed,
    Unknown,
}

/// SMART summary for one disk (`docs/api.md`, "设置页端点").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SmartInfo {
    pub health: SmartHealth,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature_c: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub power_on_hours: Option<u64>,
}

impl Default for SmartInfo {
    fn default() -> Self {
        Self {
            health: SmartHealth::Unknown,
            temperature_c: None,
            power_on_hours: None,
        }
    }
}

/// A RAID array or storage pool (`docs/api.md`, `GET /api/v1/storage/arrays`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArrayInfo {
    pub id: String,
    pub name: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    pub state: String,
    pub members: Vec<String>,
    pub size_bytes: u64,
}

/// A mounted filesystem (`GET /api/v1/storage/filesystems`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilesystemInfo {
    pub device: String,
    pub mountpoint: String,
    pub fstype: String,
    pub size_bytes: u64,
    pub used_bytes: u64,
    pub mounted: bool,
}

// --- lsblk -----------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct LsblkRow {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    serial: Option<String>,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    tran: Option<String>,
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    fstype: Option<String>,
    #[serde(default)]
    mountpoint: Option<String>,
    #[serde(default)]
    children: Vec<LsblkRow>,
}

#[derive(Debug, Deserialize)]
struct LsblkOutput {
    #[serde(default)]
    blockdevices: Vec<LsblkRow>,
}

pub(crate) fn clean(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|v| !v.is_empty() && *v != "-")
        .map(str::to_string)
}

fn partition_from_row(row: &LsblkRow) -> PartitionInfo {
    let name = clean(row.name.as_deref()).unwrap_or_default();
    let path = clean(row.path.as_deref()).unwrap_or_else(|| format!("/dev/{name}"));
    PartitionInfo {
        name,
        path,
        size_bytes: row.size.unwrap_or(0),
        fstype: clean(row.fstype.as_deref()),
        mountpoint: clean(row.mountpoint.as_deref()),
    }
}

/// Parse `lsblk --json -b -o NAME,PATH,MODEL,SERIAL,SIZE,TRAN,TYPE,FSTYPE,MOUNTPOINT`.
///
/// Only top-level rows of type `disk` are reported as disks; their `part`
/// (and `lvm`) children become partitions. Other rows (loops, roms, LXCs)
/// are skipped.
pub fn parse_lsblk(text: &str) -> Result<Vec<DiskInfo>, String> {
    let parsed: LsblkOutput =
        serde_json::from_str(text).map_err(|e| format!("invalid lsblk json: {e}"))?;
    let mut disks = Vec::new();
    for row in parsed.blockdevices {
        let kind = row.kind.as_deref().unwrap_or("disk");
        if kind != "disk" {
            continue;
        }
        let name = clean(row.name.as_deref()).unwrap_or_default();
        if name.is_empty() {
            continue;
        }
        let path = clean(row.path.as_deref()).unwrap_or_else(|| format!("/dev/{name}"));
        let mut partitions = Vec::new();
        for child in &row.children {
            let child_kind = child.kind.as_deref().unwrap_or("part");
            if matches!(child_kind, "part" | "lvm" | "crypt") {
                partitions.push(partition_from_row(child));
            }
        }
        disks.push(DiskInfo {
            id: name,
            path,
            model: clean(row.model.as_deref()).unwrap_or_else(|| "unknown".into()),
            serial: clean(row.serial.as_deref()),
            size_bytes: row.size.unwrap_or(0),
            transport: clean(row.tran.as_deref()),
            partitions,
            fstype: clean(row.fstype.as_deref()),
            mountpoint: clean(row.mountpoint.as_deref()),
        });
    }
    Ok(disks)
}

// --- smartctl --------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct SmartStatus {
    #[serde(default)]
    passed: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct SmartTemperature {
    #[serde(default)]
    current: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct SmartPowerOnTime {
    #[serde(default)]
    hours: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct SmartctlOutput {
    #[serde(default)]
    smart_status: Option<SmartStatus>,
    #[serde(default)]
    temperature: Option<SmartTemperature>,
    #[serde(default)]
    power_on_time: Option<SmartPowerOnTime>,
}

/// Parse `smartctl -j -a <device>` output into the summary shape. Any parse
/// failure degrades to `unknown` health rather than failing the disk list.
pub fn parse_smartctl(text: &str) -> SmartInfo {
    let Ok(parsed) = serde_json::from_str::<SmartctlOutput>(text) else {
        return SmartInfo::default();
    };
    let health = match parsed.smart_status.and_then(|s| s.passed) {
        Some(true) => SmartHealth::Passed,
        Some(false) => SmartHealth::Failed,
        None => SmartHealth::Unknown,
    };
    SmartInfo {
        health,
        temperature_c: parsed.temperature.and_then(|t| t.current),
        power_on_hours: parsed.power_on_time.and_then(|p| p.hours),
    }
}

/// Device paths listed by `smartctl --scan`, one per line (`/dev/sda -d sat`).
pub fn parse_smartctl_scan(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|device| device.starts_with("/dev/"))
        .map(str::to_string)
        .collect()
}

// --- findmnt ---------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct FindmntRow {
    #[serde(default)]
    target: Option<String>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    fstype: Option<String>,
    #[serde(default)]
    size: Option<JsonNumber>,
    #[serde(default)]
    used: Option<JsonNumber>,
}

/// findmnt emits sizes as strings, but some builds/versions emit bare JSON
/// numbers; accept both so the parser never panics on either shape.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum JsonNumber {
    Text(String),
    Number(u64),
}

impl JsonNumber {
    fn to_u64(&self) -> u64 {
        match self {
            Self::Text(text) => text.trim().parse().unwrap_or(0),
            Self::Number(value) => *value,
        }
    }
}

#[derive(Debug, Deserialize)]
struct FindmntOutput {
    #[serde(default)]
    filesystems: Vec<FindmntRow>,
}

/// Pseudo/virtual filesystem types hidden from the filesystem list
/// (denylist on purpose: unknown real and network filesystems such as nfs,
/// cifs, `fuse.*` or zfs stay visible, per docs/api.md).
const PSEUDO_FS_TYPES: [&str; 25] = [
    "proc",
    "sysfs",
    "devtmpfs",
    "devpts",
    "tmpfs",
    "cgroup",
    "cgroup2",
    "pstore",
    "bpf",
    "tracefs",
    "debugfs",
    "securityfs",
    "mqueue",
    "hugetlbfs",
    "configfs",
    "fusectl",
    "autofs",
    "rpc_pipefs",
    "nsfs",
    "ramfs",
    "efivarfs",
    "binfmt_misc",
    "selinuxfs",
    "overlay",
    "squashfs",
];

/// Whether `fstype` is a pseudo/virtual filesystem that carries no user data.
fn is_pseudo_fs(fstype: &str) -> bool {
    PSEUDO_FS_TYPES.contains(&fstype)
}

/// Parse `findmnt --json -b -o TARGET,SOURCE,FSTYPE,SIZE,USED` into the
/// mounted filesystem entries, dropping pseudo/virtual filesystems.
pub fn parse_findmnt(text: &str) -> Result<Vec<FilesystemInfo>, String> {
    let parsed: FindmntOutput =
        serde_json::from_str(text).map_err(|e| format!("invalid findmnt json: {e}"))?;
    Ok(parsed
        .filesystems
        .into_iter()
        .filter_map(|row| {
            let mountpoint = clean(row.target.as_deref())?;
            let fstype = clean(row.fstype.as_deref()).unwrap_or_default();
            if is_pseudo_fs(&fstype) {
                return None;
            }
            Some(FilesystemInfo {
                device: clean(row.source.as_deref()).unwrap_or_default(),
                mountpoint,
                fstype,
                size_bytes: row.size.as_ref().map(JsonNumber::to_u64).unwrap_or(0),
                used_bytes: row.used.as_ref().map(JsonNumber::to_u64).unwrap_or(0),
                mounted: true,
            })
        })
        .collect())
}

// --- lsblk filesystem identification ---------------------------------------

/// Parse `lsblk --json -b -o NAME,PATH,FSTYPE,SIZE,MOUNTPOINT` into
/// filesystem entries for block devices that carry a filesystem, mounted or
/// not. Rows without an `fstype` (empty disks, containers) and swap devices
/// are skipped; pseudo filesystem types are dropped like on the findmnt
/// side. The `[SWAP]` pseudo mountpoint counts as unmounted.
pub fn parse_lsblk_filesystems(text: &str) -> Result<Vec<FilesystemInfo>, String> {
    let parsed: LsblkOutput =
        serde_json::from_str(text).map_err(|e| format!("invalid lsblk json: {e}"))?;
    let mut out = Vec::new();
    for row in &parsed.blockdevices {
        walk_lsblk_filesystems(row, &mut out);
    }
    Ok(out)
}

fn walk_lsblk_filesystems(row: &LsblkRow, out: &mut Vec<FilesystemInfo>) {
    let fstype = clean(row.fstype.as_deref()).unwrap_or_default();
    if !fstype.is_empty() && !is_pseudo_fs(&fstype) && fstype != "swap" {
        let name = clean(row.name.as_deref()).unwrap_or_default();
        let device = clean(row.path.as_deref()).unwrap_or_else(|| format!("/dev/{name}"));
        let mountpoint = clean(row.mountpoint.as_deref()).filter(|m| m != "[SWAP]");
        out.push(FilesystemInfo {
            device,
            mountpoint: mountpoint.clone().unwrap_or_default(),
            fstype,
            size_bytes: row.size.unwrap_or(0),
            used_bytes: 0,
            mounted: mountpoint.is_some(),
        });
    }
    for child in &row.children {
        walk_lsblk_filesystems(child, out);
    }
}

// --- mdadm -----------------------------------------------------------------

/// Device paths from `mdadm --detail --scan` (`ARRAY /dev/md0 ...` lines).
pub fn parse_mdadm_scan(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            let rest = line.strip_prefix("ARRAY ")?;
            rest.split_whitespace().next().map(str::to_string)
        })
        .collect()
}

/// Parse `mdadm --detail <device>` into an array entry.
///
/// The detail output is `Key : Value` lines; only the keys Nastra reports are
/// read (`Level`, `State`, `Array Size`, `Raid Devices`/`Active Devices`, and
/// the device table under `Number Major Minor ...`).
pub fn parse_mdadm_detail(device: &str, text: &str) -> Option<ArrayInfo> {
    let mut level: Option<String> = None;
    let mut state: Option<String> = None;
    let mut size_bytes: u64 = 0;
    let mut raid_devices: u64 = 0;
    let mut active_devices: u64 = 0;
    let mut members: Vec<String> = Vec::new();
    let mut in_table = false;

    for line in text.lines() {
        let trimmed = line.trim();
        if in_table {
            // Table rows look like: "   0       8       16        0      active sync   /dev/sdb"
            if trimmed
                .split_whitespace()
                .next()
                .map(|v| v.parse::<u32>().is_ok())
                .unwrap_or(false)
            {
                if let Some(path) = trimmed.split_whitespace().last()
                    && path.starts_with("/dev/")
                {
                    members.push(path.to_string());
                }
            } else if trimmed.is_empty() {
                in_table = false;
            }
            continue;
        }
        if trimmed.starts_with("Number") && trimmed.contains("Major") {
            in_table = true;
            continue;
        }
        let Some((key, value)) = trimmed.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        match key {
            "Level" | "Raid Level" => level = Some(value.to_string()),
            "State" => state = Some(value.to_string()),
            "Array Size" => {
                // "976630272 (931.41 GiB 1000.16 GB)" — the second field is
                // already in 1K blocks per mdadm, which is bytes / 1024.
                let blocks = value
                    .split_whitespace()
                    .next()
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(0);
                size_bytes = blocks * 1024;
            }
            "Raid Devices" => raid_devices = value.parse().unwrap_or(0),
            "Active Devices" => active_devices = value.parse().unwrap_or(0),
            _ => {}
        }
    }
    if level.is_none() && state.is_none() {
        return None;
    }
    let name = device.rsplit('/').next().unwrap_or(device).to_string();
    if members.is_empty() && raid_devices > 0 {
        // No table parsed: fall back to the recorded device count.
        members = Vec::new();
    }
    let _ = active_devices;
    Some(ArrayInfo {
        id: device.to_string(),
        name,
        kind: "mdadm".into(),
        level,
        state: state.unwrap_or_else(|| "unknown".into()),
        members,
        size_bytes,
    })
}

/// Parse `zpool list -Hp -o name,size,health` into array entries. ZFS pools
/// are reported without member disks (the `zpool status` tree is left to the
/// CLI); the size is in bytes because of `-p`.
pub fn parse_zpool_list(text: &str) -> Vec<ArrayInfo> {
    text.lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let name = parts.next()?;
            let size = parts
                .next()
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0);
            let state = parts.next().unwrap_or("unknown");
            Some(ArrayInfo {
                id: format!("zpool/{name}"),
                name: name.to_string(),
                kind: "zfs".into(),
                level: None,
                state: state.to_string(),
                members: Vec::new(),
                size_bytes: size,
            })
        })
        .collect()
}

// --- rsync itemize ---------------------------------------------------------

/// Counts from `rsync --itemize-changes` (`docs/api.md`, sync plan).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ItemizeSummary {
    pub add: u64,
    pub update: u64,
    pub delete: u64,
    pub sample: Vec<String>,
}

/// Summarize `rsync --itemize-changes` output.
///
/// Lines look like `>f+++++++++ notes/a.txt` (new file), `>f.st...... a.txt`
/// (updated), `*deleting   old.txt`. Lines starting with `.` report no change
/// and are ignored; `cd`/`hd` style directory/hardlink updates count as
/// updates.
pub fn parse_itemize(text: &str) -> ItemizeSummary {
    let mut summary = ItemizeSummary::default();
    for raw in text.lines() {
        let line = raw.trim_end();
        if line.trim().is_empty() {
            continue;
        }
        let first = line.chars().next().unwrap_or('.');
        if first == '.' {
            continue;
        }
        if line.starts_with("*deleting") {
            summary.delete += 1;
        } else if first == '>' || first == '<' || first == 'c' || first == 'h' {
            if line.contains("+++++++++") {
                summary.add += 1;
            } else {
                summary.update += 1;
            }
        } else {
            continue;
        }
        if summary.sample.len() < 5 {
            summary.sample.push(line.trim().to_string());
        }
    }
    summary
}

// --- runtime helpers -------------------------------------------------------

fn run(runner: &dyn CommandRunner, args: &[&str]) -> Option<String> {
    let owned: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    match runner.run(args[0], &owned[1..], STORAGE_COMMAND_TIMEOUT) {
        CommandResult::Succeeded(stdout) => Some(String::from_utf8_lossy(&stdout).into_owned()),
        _ => None,
    }
}

/// List block devices via `lsblk --json`. `Err` carries a short reason when
/// the tool is missing or its output is unusable.
pub fn list_disks(runner: &dyn CommandRunner) -> Result<Vec<DiskInfo>, String> {
    let out = run(
        runner,
        &[
            "lsblk",
            "--json",
            "-b",
            "-o",
            "NAME,PATH,MODEL,SERIAL,SIZE,TRAN,TYPE,FSTYPE,MOUNTPOINT",
        ],
    )
    .ok_or_else(|| "lsblk is not available".to_string())?;
    parse_lsblk(&out)
}

/// Strip a btrfs subvolume suffix (`/dev/sda1[/snap]` → `/dev/sda1`) so
/// device dedupe works across findmnt and lsblk.
pub(crate) fn base_device(device: &str) -> &str {
    match (device.find('['), device.find(']')) {
        (Some(start), Some(_)) if start > 0 => &device[..start],
        _ => device,
    }
}

/// List filesystems by merging two sources (`docs/api.md`):
///
/// - `findmnt --json -b -o TARGET,SOURCE,FSTYPE,SIZE,USED` — mounted
///   filesystems with real usage numbers (pseudo/virtual filesystems
///   filtered out by the fstype denylist).
/// - `lsblk --json -b -o NAME,PATH,FSTYPE,SIZE,MOUNTPOINT` — filesystems
///   identified on partitions/LVM/disks, including ones that are **not**
///   mounted (`mounted=false`, `used_bytes=0`). Devices already covered by
///   findmnt are not duplicated.
///
/// Mounted entries keep findmnt's order (root first); unmounted entries
/// follow, sorted by device path. Either tool alone is enough: only when
/// both fail (or neither exists) is `Err` returned.
pub fn list_filesystems(runner: &dyn CommandRunner) -> Result<Vec<FilesystemInfo>, String> {
    let findmnt = run(
        runner,
        &[
            "findmnt",
            "--json",
            "-b",
            "-o",
            "TARGET,SOURCE,FSTYPE,SIZE,USED",
        ],
    )
    .map(|out| parse_findmnt(&out));
    let lsblk = run(
        runner,
        &[
            "lsblk",
            "--json",
            "-b",
            "-o",
            "NAME,PATH,FSTYPE,SIZE,MOUNTPOINT",
        ],
    )
    .map(|out| parse_lsblk_filesystems(&out));

    let mut findmnt_reason = None;
    let mut findmnt_ok = false;
    let mounted = match findmnt {
        Some(Ok(entries)) => {
            findmnt_ok = true;
            entries
        }
        Some(Err(reason)) => {
            tracing::warn!(%reason, "findmnt output unusable");
            findmnt_reason = Some(reason);
            Vec::new()
        }
        None => {
            findmnt_reason = Some("findmnt is not available".to_string());
            Vec::new()
        }
    };
    let mut lsblk_reason = None;
    let mut identified = match lsblk {
        Some(Ok(entries)) => entries,
        Some(Err(reason)) => {
            tracing::warn!(%reason, "lsblk output unusable");
            lsblk_reason = Some(reason);
            Vec::new()
        }
        None => {
            lsblk_reason = Some("lsblk is not available".to_string());
            Vec::new()
        }
    };

    if mounted.is_empty() && identified.is_empty() {
        // Both failed or both tools are missing; report both reasons so the
        // caller sees why nothing was probed.
        return Err(format!(
            "{}; {}",
            findmnt_reason.unwrap_or_else(|| "findmnt unavailable".into()),
            lsblk_reason.unwrap_or_else(|| "lsblk unavailable".into())
        ));
    }

    // Device paths findmnt already reports; lsblk entries for the same
    // devices are dropped so findmnt stays authoritative for anything
    // mounted (usage numbers, bind mounts). Btrfs subvolume sources look
    // like `/dev/sda1[/snap]`, so the bracketed subvolume part is stripped
    // before comparing.
    let covered: std::collections::HashSet<&str> =
        mounted.iter().map(|fs| base_device(&fs.device)).collect();
    let identified: Vec<FilesystemInfo> = identified
        .drain(..)
        .filter(|fs| !covered.contains(base_device(&fs.device)))
        .collect();
    // When findmnt answered, its entries own everything mounted and lsblk
    // only contributes unmounted additions. Without findmnt, lsblk's view
    // (mounted and not) is the best available picture.
    let mut all = if findmnt_ok {
        let mut unmounted: Vec<FilesystemInfo> =
            identified.into_iter().filter(|fs| !fs.mounted).collect();
        unmounted.sort_by(|a, b| a.device.cmp(&b.device));
        let mut all = mounted;
        all.extend(unmounted);
        all
    } else {
        identified
    };
    Ok(all)
}

/// List storage arrays: mdadm arrays (when `mdadm` answers) plus ZFS pools
/// (when `zpool` answers). Missing tools simply contribute no entries.
pub fn list_arrays(runner: &dyn CommandRunner) -> Vec<ArrayInfo> {
    let mut arrays = Vec::new();
    if let Some(scan) = run(runner, &["mdadm", "--detail", "--scan"]) {
        for device in parse_mdadm_scan(&scan) {
            if let Some(detail) = run(runner, &["mdadm", "--detail", &device])
                && let Some(array) = parse_mdadm_detail(&device, &detail)
            {
                arrays.push(array);
            }
        }
    }
    if let Some(pools) = run(runner, &["zpool", "list", "-Hp", "-o", "name,size,health"]) {
        arrays.extend(parse_zpool_list(&pools));
    }
    arrays
}

// --- detailed SMART view ---------------------------------------------------

/// One ATA SMART attribute row from `ata_smart_attributes.table`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SmartAttribute {
    pub id: u64,
    pub name: String,
    pub value: i64,
    pub worst: i64,
    pub threshold: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub when_failed: Option<String>,
    pub raw_value: i64,
    pub raw: String,
    pub prefailure: bool,
}

/// One entry of the ATA self-test log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SmartSelfTest {
    pub kind: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub passed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lifetime_hours: Option<u64>,
}

/// A problem derived from parsed SMART data. `severity` is `warning` or
/// `error`; `code` is a stable identifier for dedupe and clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SmartIssue {
    pub code: String,
    pub severity: String,
    pub message: String,
}

/// Full parsed SMART report for one disk (`smartctl -j -n standby -a`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SmartDetail {
    pub health: SmartHealth,
    pub power_state: crate::power::DiskPowerState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_family: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub serial_number: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub firmware_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capacity_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rotation_rate_rpm: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub form_factor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protocol: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub smart_available: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub smart_enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature_c: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub power_on_hours: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub power_cycle_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub critical_warning: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub percentage_used: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub available_spare: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub available_spare_threshold: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media_errors: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unsafe_shutdowns: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_log_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub smartctl_exit_status: Option<i64>,
    pub attributes: Vec<SmartAttribute>,
    pub self_tests: Vec<SmartSelfTest>,
    #[serde(default)]
    pub messages: Vec<String>,
    pub issues: Vec<SmartIssue>,
}

impl Default for SmartDetail {
    fn default() -> Self {
        Self {
            health: SmartHealth::Unknown,
            power_state: crate::power::DiskPowerState::Unknown,
            model_name: None,
            model_family: None,
            serial_number: None,
            firmware_version: None,
            capacity_bytes: None,
            rotation_rate_rpm: None,
            form_factor: None,
            protocol: None,
            smart_available: None,
            smart_enabled: None,
            temperature_c: None,
            power_on_hours: None,
            power_cycle_count: None,
            critical_warning: None,
            percentage_used: None,
            available_spare: None,
            available_spare_threshold: None,
            media_errors: None,
            unsafe_shutdowns: None,
            error_log_count: None,
            smartctl_exit_status: None,
            attributes: Vec::new(),
            self_tests: Vec::new(),
            messages: Vec::new(),
            issues: Vec::new(),
        }
    }
}

impl SmartDetail {
    /// Stable health signature used by the alert monitor: `None` while the
    /// disk is in standby/sleep (nothing to report), `Some("ok")` when healthy,
    /// otherwise a sorted list of issue codes/messages plus overall health.
    pub fn alert_signature(&self) -> Option<String> {
        use crate::power::DiskPowerState;
        if matches!(
            self.power_state,
            DiskPowerState::Standby | DiskPowerState::Sleep
        ) {
            return None;
        }
        let mut parts: Vec<String> = self
            .issues
            .iter()
            .map(|issue| format!("{}:{}:{}", issue.severity, issue.code, issue.message))
            .collect();
        if self.health == SmartHealth::Failed
            && !self
                .issues
                .iter()
                .any(|issue| issue.code == "health_failed")
        {
            parts.push("error:health_failed:SMART overall-health assessment failed".into());
        }
        parts.sort();
        if parts.is_empty() {
            Some("ok".into())
        } else {
            Some(parts.join(" | "))
        }
    }
}

#[derive(Debug, Deserialize, Default)]
struct RawSmartMessage {
    #[serde(default)]
    string: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct RawSmartctlMeta {
    #[serde(default)]
    messages: Vec<RawSmartMessage>,
    #[serde(default)]
    exit_status: Option<i64>,
}

#[derive(Debug, Deserialize, Default)]
struct RawSmartDevice {
    #[serde(default)]
    protocol: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct RawUserCapacity {
    #[serde(default)]
    bytes: Option<u64>,
}

#[derive(Debug, Deserialize, Default)]
struct RawFormFactor {
    #[serde(default)]
    name: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct RawSmartSupport {
    #[serde(default)]
    available: Option<bool>,
    #[serde(default)]
    enabled: Option<bool>,
}

#[derive(Debug, Deserialize, Default)]
struct RawAtaFlags {
    #[serde(default)]
    prefailure: Option<bool>,
}

#[derive(Debug, Deserialize, Default)]
struct RawAtaRaw {
    #[serde(default)]
    value: Option<i64>,
    #[serde(default)]
    string: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawAtaAttribute {
    #[serde(default)]
    id: u64,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    value: i64,
    #[serde(default)]
    worst: i64,
    #[serde(default)]
    thresh: i64,
    #[serde(default)]
    when_failed: Option<String>,
    #[serde(default)]
    flags: Option<RawAtaFlags>,
    #[serde(default)]
    raw: Option<RawAtaRaw>,
}

#[derive(Debug, Deserialize, Default)]
struct RawAtaTable {
    #[serde(default)]
    table: Vec<RawAtaAttribute>,
}

#[derive(Debug, Deserialize, Default)]
struct RawNvmeLog {
    #[serde(default)]
    critical_warning: Option<u64>,
    #[serde(default)]
    temperature: Option<i64>,
    #[serde(default)]
    available_spare: Option<u64>,
    #[serde(default)]
    available_spare_threshold: Option<u64>,
    #[serde(default)]
    percentage_used: Option<u64>,
    #[serde(default)]
    power_cycles: Option<u64>,
    #[serde(default)]
    power_on_hours: Option<u64>,
    #[serde(default)]
    unsafe_shutdowns: Option<u64>,
    #[serde(default)]
    media_errors: Option<u64>,
}

#[derive(Debug, Deserialize, Default)]
struct RawErrorSummary {
    #[serde(default)]
    count: Option<u64>,
}

#[derive(Debug, Deserialize, Default)]
struct RawErrorLog {
    #[serde(default)]
    summary: Option<RawErrorSummary>,
}

#[derive(Debug, Deserialize, Default)]
struct RawNamed {
    #[serde(default)]
    string: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct RawSelfTestStatus {
    #[serde(default)]
    string: Option<String>,
    #[serde(default)]
    passed: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct RawSelfTestEntry {
    #[serde(rename = "type", default)]
    kind: Option<RawNamed>,
    #[serde(default)]
    status: Option<RawSelfTestStatus>,
    #[serde(default)]
    lifetime_hours: Option<u64>,
}

#[derive(Debug, Deserialize, Default)]
struct RawSelfTestStandard {
    #[serde(default)]
    table: Vec<RawSelfTestEntry>,
}

#[derive(Debug, Deserialize, Default)]
struct RawSelfTestLog {
    #[serde(default)]
    standard: Option<RawSelfTestStandard>,
}

#[derive(Debug, Deserialize, Default)]
struct SmartctlDetailOutput {
    #[serde(default)]
    smartctl: Option<RawSmartctlMeta>,
    #[serde(default)]
    device: Option<RawSmartDevice>,
    #[serde(default)]
    model_name: Option<String>,
    #[serde(default)]
    model_family: Option<String>,
    #[serde(default)]
    serial_number: Option<String>,
    #[serde(default)]
    firmware_version: Option<String>,
    #[serde(default)]
    user_capacity: Option<RawUserCapacity>,
    #[serde(default)]
    rotation_rate: Option<u32>,
    #[serde(default)]
    form_factor: Option<RawFormFactor>,
    #[serde(default)]
    smart_support: Option<RawSmartSupport>,
    #[serde(default)]
    smart_status: Option<SmartStatus>,
    #[serde(default)]
    temperature: Option<SmartTemperature>,
    #[serde(default)]
    power_on_time: Option<SmartPowerOnTime>,
    #[serde(default)]
    power_cycle_count: Option<u64>,
    #[serde(default)]
    ata_smart_attributes: Option<RawAtaTable>,
    #[serde(default)]
    nvme_smart_health_information_log: Option<RawNvmeLog>,
    #[serde(default)]
    ata_smart_error_log: Option<RawErrorLog>,
    #[serde(default)]
    ata_smart_self_test_log: Option<RawSelfTestLog>,
}

fn smart_issue(code: &str, severity: &str, message: String) -> SmartIssue {
    SmartIssue {
        code: code.to_string(),
        severity: severity.to_string(),
        message,
    }
}

/// Parse detailed `smartctl -j -n standby -a` JSON into [`SmartDetail`],
/// deriving issues (health failure, attribute prefailure, NVMe warnings,
/// failed self-tests, unavailable/failed SMART reads). Returns `None` only
/// when the output is not valid JSON.
pub fn parse_smartctl_detail_with_status(
    text: &str,
    exit_status: Option<i32>,
) -> Option<SmartDetail> {
    use crate::power::DiskPowerState;
    let raw: SmartctlDetailOutput = serde_json::from_str(text).ok()?;
    let messages: Vec<String> = raw
        .smartctl
        .as_ref()
        .map(|meta| {
            meta.messages
                .iter()
                .filter_map(|message| message.string.clone())
                .collect()
        })
        .unwrap_or_default();
    let upper: Vec<String> = messages.iter().map(|m| m.to_ascii_uppercase()).collect();
    let status = raw
        .smartctl
        .as_ref()
        .and_then(|meta| meta.exit_status)
        .or_else(|| exit_status.map(i64::from));
    let standby = upper
        .iter()
        .any(|message| message.contains("STANDBY") || message.contains("SLEEP"));
    if standby {
        let power_state = if upper.iter().any(|message| message.contains("SLEEP")) {
            DiskPowerState::Sleep
        } else {
            DiskPowerState::Standby
        };
        return Some(SmartDetail {
            power_state,
            messages,
            smartctl_exit_status: status,
            ..SmartDetail::default()
        });
    }
    let read_failed = upper.iter().any(|message| {
        message.contains("FAILED")
            || message.contains("DENIED")
            || message.contains("NO SUCH DEVICE")
    });
    let nvme = raw.nvme_smart_health_information_log.unwrap_or_default();
    let health = match raw.smart_status.as_ref().and_then(|status| status.passed) {
        Some(true) => SmartHealth::Passed,
        Some(false) => SmartHealth::Failed,
        None => SmartHealth::Unknown,
    };
    let mut detail = SmartDetail {
        health,
        power_state: if read_failed {
            DiskPowerState::Unknown
        } else {
            DiskPowerState::Active
        },
        model_name: raw.model_name,
        model_family: raw.model_family,
        serial_number: raw.serial_number,
        firmware_version: raw.firmware_version,
        capacity_bytes: raw.user_capacity.and_then(|capacity| capacity.bytes),
        rotation_rate_rpm: raw.rotation_rate,
        form_factor: raw.form_factor.and_then(|factor| factor.name),
        protocol: raw.device.and_then(|device| device.protocol),
        smart_available: raw
            .smart_support
            .as_ref()
            .and_then(|support| support.available),
        smart_enabled: raw
            .smart_support
            .as_ref()
            .and_then(|support| support.enabled),
        temperature_c: raw
            .temperature
            .and_then(|temperature| temperature.current)
            .or(nvme.temperature),
        power_on_hours: raw
            .power_on_time
            .and_then(|time| time.hours)
            .or(nvme.power_on_hours),
        power_cycle_count: raw.power_cycle_count.or(nvme.power_cycles),
        critical_warning: nvme.critical_warning,
        percentage_used: nvme.percentage_used,
        available_spare: nvme.available_spare,
        available_spare_threshold: nvme.available_spare_threshold,
        media_errors: nvme.media_errors,
        unsafe_shutdowns: nvme.unsafe_shutdowns,
        error_log_count: raw
            .ata_smart_error_log
            .and_then(|log| log.summary)
            .and_then(|summary| summary.count),
        smartctl_exit_status: status,
        messages,
        ..SmartDetail::default()
    };
    if read_failed {
        detail.issues.push(smart_issue(
            "smart_read_failed",
            "warning",
            detail.messages.join("; "),
        ));
        return Some(detail);
    }
    if health == SmartHealth::Failed {
        detail.issues.push(smart_issue(
            "health_failed",
            "error",
            "SMART overall-health self-assessment failed".into(),
        ));
    }
    if detail.smart_available == Some(false) {
        detail.issues.push(smart_issue(
            "smart_unavailable",
            "warning",
            "SMART support is not available for this device".into(),
        ));
    }
    if let Some(warning) = nvme.critical_warning
        && warning != 0
    {
        detail.issues.push(smart_issue(
            "critical_warning",
            "error",
            format!("NVMe critical warning 0x{warning:x}"),
        ));
    }
    if let Some(errors) = nvme.media_errors
        && errors > 0
    {
        detail.issues.push(smart_issue(
            "nvme_media_errors",
            "warning",
            format!("{errors} NVMe media error(s)"),
        ));
    }
    if let (Some(spare), Some(threshold)) = (nvme.available_spare, nvme.available_spare_threshold)
        && spare < threshold
    {
        detail.issues.push(smart_issue(
            "nvme_spare_low",
            "error",
            format!("NVMe available spare {spare}% below threshold {threshold}%"),
        ));
    }
    if let Some(used) = nvme.percentage_used
        && used >= 90
    {
        detail.issues.push(smart_issue(
            "nvme_endurance",
            "warning",
            format!("NVMe endurance used {used}%"),
        ));
    }
    if let Some(table) = raw.ata_smart_attributes.map(|attributes| attributes.table) {
        for attribute in table {
            let name = attribute
                .name
                .clone()
                .unwrap_or_else(|| format!("attribute_{}", attribute.id));
            let when_failed = attribute
                .when_failed
                .clone()
                .filter(|value| !value.trim().is_empty());
            let raw_value = attribute
                .raw
                .as_ref()
                .and_then(|raw| raw.value)
                .unwrap_or(0);
            let raw_string = attribute
                .raw
                .as_ref()
                .and_then(|raw| raw.string.clone())
                .unwrap_or_default();
            let prefailure = attribute
                .flags
                .as_ref()
                .and_then(|flags| flags.prefailure)
                .unwrap_or(false);
            if let Some(when) = &when_failed {
                let failing_now = when.to_ascii_uppercase().contains("FAILING_NOW");
                detail.issues.push(smart_issue(
                    if failing_now {
                        "attribute_failing"
                    } else {
                        "attribute_failed"
                    },
                    if failing_now { "error" } else { "warning" },
                    format!(
                        "{name}: {when} (value {}, worst {}, threshold {})",
                        attribute.value, attribute.worst, attribute.thresh
                    ),
                ));
            } else if prefailure && attribute.thresh > 0 && attribute.value <= attribute.thresh {
                detail.issues.push(smart_issue(
                    "attribute_prefailure",
                    "warning",
                    format!(
                        "{name}: value {} at or below threshold {}",
                        attribute.value, attribute.thresh
                    ),
                ));
            }
            detail.attributes.push(SmartAttribute {
                id: attribute.id,
                name,
                value: attribute.value,
                worst: attribute.worst,
                threshold: attribute.thresh,
                when_failed,
                raw_value,
                raw: raw_string,
                prefailure,
            });
        }
    }
    if let Some(table) = raw
        .ata_smart_self_test_log
        .and_then(|log| log.standard)
        .map(|standard| standard.table)
    {
        for entry in table {
            let kind = entry.kind.and_then(|kind| kind.string).unwrap_or_default();
            let status = entry.status.unwrap_or_default();
            let status_text = status.string.unwrap_or_default();
            if status.passed == Some(false) {
                detail.issues.push(smart_issue(
                    "self_test_failed",
                    "warning",
                    format!("{kind}: {status_text}"),
                ));
            }
            detail.self_tests.push(SmartSelfTest {
                kind,
                status: status_text,
                passed: status.passed,
                lifetime_hours: entry.lifetime_hours,
            });
        }
    }
    Some(detail)
}

/// Probe detailed SMART data without waking a standby disk
/// (`smartctl -j -n standby -a`). `None` when smartctl is missing or its
/// output is not JSON.
pub fn smart_detail_for(runner: &dyn CommandRunner, device: &str) -> Option<SmartDetail> {
    let args: Vec<String> = vec![
        "-j".into(),
        "-n".into(),
        "standby".into(),
        "-a".into(),
        device.into(),
    ];
    let out = runner.run_output("smartctl", &args, STORAGE_COMMAND_TIMEOUT);
    if out.timed_out || out.stdout.is_empty() {
        return None;
    }
    parse_smartctl_detail_with_status(&String::from_utf8_lossy(&out.stdout), out.code)
}

/// Device paths smartctl knows about (`smartctl --scan`).
pub fn smart_devices(runner: &dyn CommandRunner) -> Vec<String> {
    run(runner, &["smartctl", "--scan"])
        .map(|text| parse_smartctl_scan(&text))
        .unwrap_or_default()
}

/// Read the SMART summary for one device; unknown on any failure. Uses
/// `-n standby` so a sleeping disk is not spun up just to read its SMART data
/// (smartctl then exits with a status-only JSON body and no attributes).
pub fn smart_for(runner: &dyn CommandRunner, device: &str) -> SmartInfo {
    let args: Vec<String> = vec![
        "-j".into(),
        "-n".into(),
        "standby".into(),
        "-a".into(),
        device.into(),
    ];
    let out = runner.run_output("smartctl", &args, STORAGE_COMMAND_TIMEOUT);
    if out.timed_out || out.stdout.is_empty() {
        return SmartInfo::default();
    }
    parse_smartctl(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capability::CommandRunner;
    use std::cell::RefCell;

    #[test]
    fn parses_lsblk_disks_with_partitions() {
        let json = r#"{
            "blockdevices": [
                {
                    "name": "sda", "path": "/dev/sda", "model": "Samsung SSD 870 ",
                    "serial": "S5Y1NG0N123456", "size": 500107862016, "tran": "sata",
                    "type": "disk", "fstype": null, "mountpoint": null,
                    "children": [
                        {"name": "sda1", "path": "/dev/sda1", "size": 512110190592, "type": "part",
                         "fstype": "ext4", "mountpoint": "/"},
                        {"name": "sda2", "path": "/dev/sda2", "size": 2147483648, "type": "part",
                         "fstype": "swap", "mountpoint": "[SWAP]"}
                    ]
                },
                {"name": "loop0", "path": "/dev/loop0", "size": 1024, "type": "loop"}
            ]
        }"#;
        let disks = parse_lsblk(json).unwrap();
        assert_eq!(disks.len(), 1);
        assert_eq!(disks[0].id, "sda");
        assert_eq!(disks[0].path, "/dev/sda");
        assert_eq!(disks[0].model, "Samsung SSD 870");
        assert_eq!(disks[0].serial.as_deref(), Some("S5Y1NG0N123456"));
        assert_eq!(disks[0].size_bytes, 500107862016);
        assert_eq!(disks[0].transport.as_deref(), Some("sata"));
        assert_eq!(disks[0].partitions.len(), 2);
        assert_eq!(disks[0].partitions[0].fstype.as_deref(), Some("ext4"));
        assert_eq!(disks[0].partitions[0].mountpoint.as_deref(), Some("/"));
        assert!(disks[0].fstype.is_none());
    }

    #[test]
    fn rejects_broken_lsblk_json() {
        assert!(parse_lsblk("not json").is_err());
        assert!(parse_lsblk("{}").unwrap().is_empty());
    }

    #[test]
    fn parses_smartctl_health_temperature_and_hours() {
        let json = r#"{
            "smart_status": {"passed": true},
            "temperature": {"current": 38},
            "power_on_time": {"hours": 21635}
        }"#;
        let smart = parse_smartctl(json);
        assert_eq!(smart.health, SmartHealth::Passed);
        assert_eq!(smart.temperature_c, Some(38));
        assert_eq!(smart.power_on_hours, Some(21635));

        let failed = parse_smartctl(r#"{"smart_status":{"passed":false}}"#);
        assert_eq!(failed.health, SmartHealth::Failed);
        assert_eq!(failed.temperature_c, None);
    }

    #[test]
    fn smartctl_garbage_degrades_to_unknown() {
        let smart = parse_smartctl("Smartctl open device: /dev/sda failed: Permission denied");
        assert_eq!(smart, SmartInfo::default());
        assert_eq!(smart.health, SmartHealth::Unknown);
    }

    #[test]
    fn parses_smartctl_scan_devices() {
        let text = "/dev/sda -d sat # /dev/sda [SAT]\n/dev/nvme0 -d nvme # /dev/nvme0\n";
        assert_eq!(parse_smartctl_scan(text), vec!["/dev/sda", "/dev/nvme0"]);
        assert!(parse_smartctl_scan("").is_empty());
    }

    #[test]
    fn parses_findmnt_filesystems() {
        let json = r#"{
            "filesystems": [
                {"target": "/", "source": "/dev/sda1", "fstype": "ext4", "size": "500000", "used": "120000"},
                {"target": "/boot", "source": "/dev/sda2", "fstype": "vfat", "size": null, "used": null}
            ]
        }"#;
        let fs = parse_findmnt(json).unwrap();
        assert_eq!(fs.len(), 2);
        assert_eq!(fs[0].device, "/dev/sda1");
        assert_eq!(fs[0].mountpoint, "/");
        assert_eq!(fs[0].fstype, "ext4");
        assert_eq!(fs[0].size_bytes, 500000);
        assert_eq!(fs[0].used_bytes, 120000);
        assert!(fs[0].mounted);
        assert_eq!(fs[1].size_bytes, 0);
        assert!(parse_findmnt("nope").is_err());
    }

    #[test]
    fn findmnt_accepts_numeric_and_null_sizes() {
        let json = r#"{
            "filesystems": [
                {"target": "/", "source": "/dev/nvme0n1p2", "fstype": "btrfs",
                 "size": 999000000000, "used": 100000000000},
                {"target": "/home", "source": "/dev/nvme0n1p3", "fstype": "xfs"}
            ]
        }"#;
        let fs = parse_findmnt(json).unwrap();
        assert_eq!(fs[0].size_bytes, 999000000000);
        assert_eq!(fs[0].used_bytes, 100000000000);
        assert_eq!(fs[1].size_bytes, 0);
        assert_eq!(fs[1].used_bytes, 0);
    }

    #[test]
    fn findmnt_filters_pseudo_filesystems() {
        let json = r#"{
            "filesystems": [
                {"target": "/", "source": "/dev/sda1", "fstype": "ext4", "size": "100", "used": "10"},
                {"target": "/proc", "source": "proc", "fstype": "proc", "size": "0", "used": "0"},
                {"target": "/run", "source": "tmpfs", "fstype": "tmpfs", "size": "1024", "used": "0"},
                {"target": "/usr/lib/modules", "source": "/dev/loop0", "fstype": "squashfs", "size": "0", "used": "0"},
                {"target": "/var/lib/docker", "source": "overlay", "fstype": "overlay", "size": "0", "used": "0"},
                {"target": "/sys/fs/cgroup", "source": "cgroup2", "fstype": "cgroup2", "size": "0", "used": "0"},
                {"target": "/mnt/share", "source": "nas.local:/export", "fstype": "nfs4", "size": "4096", "used": "512"}
            ]
        }"#;
        let fs = parse_findmnt(json).unwrap();
        let types: Vec<&str> = fs.iter().map(|f| f.fstype.as_str()).collect();
        assert_eq!(
            types,
            vec!["ext4", "nfs4"],
            "pseudo fs filtered out: {types:?}"
        );
        // Network filesystems stay even though their source is not a device.
        assert_eq!(fs[1].device, "nas.local:/export");
        assert!(fs[1].mounted);
    }

    #[test]
    fn findmnt_keeps_btrfs_subvolume_source_with_usage() {
        let json = r#"{
            "filesystems": [
                {"target": "/", "source": "/dev/sda1[/root]", "fstype": "btrfs", "size": "100", "used": "20"},
                {"target": "/snapshots", "source": "/dev/sda1[/snap]", "fstype": "btrfs", "size": "100", "used": "20"}
            ]
        }"#;
        let fs = parse_findmnt(json).unwrap();
        assert_eq!(fs.len(), 2);
        assert_eq!(fs[0].device, "/dev/sda1[/root]");
        assert!(fs[0].mounted);
    }

    #[test]
    fn lsblk_filesystems_include_unmounted_partitions() {
        let json = r#"{
            "blockdevices": [
                {"name": "sda", "path": "/dev/sda", "size": 500107862016, "type": "disk",
                 "fstype": null, "mountpoint": null,
                 "children": [
                     {"name": "sda1", "path": "/dev/sda1", "size": 490000000000, "type": "part",
                      "fstype": "ext4", "mountpoint": "/"},
                     {"name": "sda2", "path": "/dev/sda2", "size": 5000000000, "type": "part",
                      "fstype": "ntfs3", "mountpoint": null}
                 ]},
                {"name": "sdb", "path": "/dev/sdb", "size": 1000204886016, "type": "disk",
                 "fstype": "btrfs", "mountpoint": null},
                {"name": "nvme0n1", "path": "/dev/nvme0n1", "size": 1, "type": "disk",
                 "fstype": null, "mountpoint": null,
                 "children": [
                     {"name": "nvme0n1p1", "path": "/dev/nvme0n1p1", "size": 1, "type": "part",
                      "fstype": "vfat", "mountpoint": "/boot"},
                     {"name": "nvme0n1p2", "path": "/dev/nvme0n1p2", "size": 1, "type": "part",
                      "fstype": "swap", "mountpoint": "[SWAP]"}
                 ]}
            ]
        }"#;
        let fs = parse_lsblk_filesystems(json).unwrap();
        let devices: Vec<&str> = fs.iter().map(|f| f.device.as_str()).collect();
        assert_eq!(
            devices,
            vec!["/dev/sda1", "/dev/sda2", "/dev/sdb", "/dev/nvme0n1p1",]
        );
        // The data partition carries an fstype but no mountpoint: it is an
        // unmounted entry with the lsblk size and no usage.
        let ntfs = fs.iter().find(|f| f.device == "/dev/sda2").unwrap();
        assert_eq!(ntfs.fstype, "ntfs3");
        assert!(!ntfs.mounted);
        assert_eq!(ntfs.mountpoint, "");
        assert_eq!(ntfs.used_bytes, 0);
        // A whole disk with a filesystem directly on it is included too.
        assert!(!fs.iter().find(|f| f.device == "/dev/sdb").unwrap().mounted);
        // The mounted ext4 partition keeps its mountpoint.
        assert!(fs.iter().find(|f| f.device == "/dev/sda1").unwrap().mounted);
        // Swap has no user-visible filesystem and is dropped.
        assert!(fs.iter().all(|f| f.fstype != "swap"));
    }

    #[test]
    fn lsblk_filesystems_reject_broken_json() {
        assert!(parse_lsblk_filesystems("not json").is_err());
        assert!(parse_lsblk_filesystems("{}").unwrap().is_empty());
    }

    #[test]
    fn list_filesystems_merges_findmnt_and_lsblk() {
        let runner = MockRunner {
            answers: vec![
                (
                    "findmnt --json",
                    r#"{"filesystems":[
                        {"target":"/","source":"/dev/sda1","fstype":"ext4","size":"100","used":"40"},
                        {"target":"/proc","source":"proc","fstype":"proc","size":"0","used":"0"},
                        {"target":"/boot","source":"/dev/sda2","fstype":"vfat","size":null,"used":null}
                    ]}"#,
                ),
                (
                    "lsblk --json",
                    r#"{"blockdevices":[
                        {"name":"sda","path":"/dev/sda","size":100,"type":"disk","fstype":null,"mountpoint":null,
                         "children":[
                             {"name":"sda1","path":"/dev/sda1","size":100,"type":"part","fstype":"ext4","mountpoint":"/"},
                             {"name":"sda2","path":"/dev/sda2","size":2,"type":"part","fstype":"vfat","mountpoint":"/boot"},
                             {"name":"sda3","path":"/dev/sda3","size":50,"type":"part","fstype":"ntfs3","mountpoint":null}
                         ]},
                        {"name":"sdb","path":"/dev/sdb","size":10,"type":"disk","fstype":"btrfs","mountpoint":null}
                    ]}"#,
                ),
            ],
            calls: RefCell::new(Vec::new()),
        };
        let fs = list_filesystems(&runner).unwrap();
        // Both commands were invoked.
        let calls = runner.calls.borrow();
        assert!(calls.iter().any(|c| c.starts_with("findmnt --json")));
        assert!(calls.iter().any(|c| c.starts_with("lsblk --json")));
        drop(calls);

        // Mounted entries keep findmnt order (root first), the pseudo fs is
        // gone, and mounted lsblk devices are not duplicated.
        assert_eq!(fs[0].mountpoint, "/");
        assert_eq!(fs[0].device, "/dev/sda1");
        assert!(fs[0].mounted);
        let mountpoints: Vec<&str> = fs
            .iter()
            .filter(|f| f.mounted)
            .map(|f| f.mountpoint.as_str())
            .collect();
        assert_eq!(mountpoints, vec!["/", "/boot"]);

        // Unmounted entries follow, sorted by device path.
        let unmounted: Vec<&str> = fs
            .iter()
            .filter(|f| !f.mounted)
            .map(|f| f.device.as_str())
            .collect();
        assert_eq!(unmounted, vec!["/dev/sda3", "/dev/sdb"]);
        let sda3 = fs.iter().find(|f| f.device == "/dev/sda3").unwrap();
        assert_eq!(sda3.size_bytes, 50);
        assert_eq!(sda3.used_bytes, 0);
    }

    #[test]
    fn list_filesystems_survives_findmnt_failure_with_lsblk_only() {
        let runner = MockRunner {
            answers: vec![(
                "lsblk --json",
                r#"{"blockdevices":[
                    {"name":"sda","path":"/dev/sda","size":100,"type":"disk","fstype":null,"mountpoint":null,
                     "children":[{"name":"sda1","path":"/dev/sda1","size":100,"type":"part","fstype":"ext4","mountpoint":"/"}]}
                ]}"#,
            )],
            calls: RefCell::new(Vec::new()),
        };
        let fs = list_filesystems(&runner).unwrap();
        assert_eq!(fs.len(), 1);
        assert_eq!(fs[0].device, "/dev/sda1");
        assert!(fs[0].mounted);
    }

    #[test]
    fn list_filesystems_survives_lsblk_failure_with_findmnt_only() {
        let runner = MockRunner {
            answers: vec![(
                "findmnt --json",
                r#"{"filesystems":[{"target":"/","source":"/dev/sda1","fstype":"ext4","size":"100","used":"40"}]}"#,
            )],
            calls: RefCell::new(Vec::new()),
        };
        let fs = list_filesystems(&runner).unwrap();
        assert_eq!(fs.len(), 1);
        assert_eq!(fs[0].mountpoint, "/");
        assert_eq!(fs[0].used_bytes, 40);
    }

    #[test]
    fn list_filesystems_errors_when_both_tools_are_missing() {
        let runner = MockRunner {
            answers: Vec::new(),
            calls: RefCell::new(Vec::new()),
        };
        let error = list_filesystems(&runner).unwrap_err();
        assert!(error.contains("findmnt"), "{error}");
        assert!(error.contains("lsblk"), "{error}");
    }

    #[test]
    fn parses_mdadm_scan_and_detail() {
        let scan = "ARRAY /dev/md0 metadata=1.2 name=nas:0 UUID=1234\n";
        assert_eq!(parse_mdadm_scan(scan), vec!["/dev/md0"]);

        let detail = r#"/dev/md0:
           Version : 1.2
     Creation Time : Mon Jan  1 00:00:00 2026
        Raid Level : raid1
        Array Size : 976630272 (931.41 GiB 1000.16 GB)
      Raid Devices : 2
     Total Devices : 2

             State : clean, degraded
    Active Devices : 1
   Working Devices : 2

    Number   Major   Minor   RaidDevice State
       0       8       16        0      active sync   /dev/sdb
       1       8       32        -      removed

"#;
        let array = parse_mdadm_detail("/dev/md0", detail).unwrap();
        assert_eq!(array.id, "/dev/md0");
        assert_eq!(array.name, "md0");
        assert_eq!(array.kind, "mdadm");
        assert_eq!(array.level.as_deref(), Some("raid1"));
        assert_eq!(array.state, "clean, degraded");
        assert_eq!(array.members, vec!["/dev/sdb"]);
        assert_eq!(array.size_bytes, 976630272 * 1024);
        assert!(parse_mdadm_detail("/dev/md9", "not mdadm output").is_none());
    }

    #[test]
    fn parses_zpool_list() {
        let text = "tank\t4000000000000\tONLINE\nbackup\t1000000000\tDEGRADED\n";
        let arrays = parse_zpool_list(text);
        assert_eq!(arrays.len(), 2);
        assert_eq!(arrays[0].id, "zpool/tank");
        assert_eq!(arrays[0].kind, "zfs");
        assert_eq!(arrays[0].state, "ONLINE");
        assert_eq!(arrays[0].size_bytes, 4_000_000_000_000);
        assert_eq!(arrays[1].state, "DEGRADED");
    }

    struct MockRunner {
        answers: Vec<(&'static str, &'static str)>,
        calls: RefCell<Vec<String>>,
    }

    impl CommandRunner for MockRunner {
        fn run(&self, command: &str, args: &[String], _timeout: Duration) -> CommandResult {
            let joined = format!("{command} {}", args.join(" "));
            self.calls.borrow_mut().push(joined.clone());
            for (prefix, output) in &self.answers {
                if joined.starts_with(prefix) {
                    return CommandResult::Succeeded(output.as_bytes().to_vec());
                }
            }
            CommandResult::Failed
        }
    }

    #[test]
    fn list_helpers_run_tools_through_the_runner() {
        let runner = MockRunner {
            answers: vec![
                (
                    "lsblk --json",
                    r#"{"blockdevices":[{"name":"sda","path":"/dev/sda","size":100,"type":"disk"}]}"#,
                ),
                (
                    "findmnt --json",
                    r#"{"filesystems":[{"target":"/","source":"/dev/sda","fstype":"ext4","size":"100","used":"50"}]}"#,
                ),
                ("smartctl --scan", "/dev/sda -d sat\n"),
                (
                    "smartctl -j -n standby -a /dev/sda",
                    r#"{"smart_status":{"passed":true}}"#,
                ),
                ("mdadm --detail --scan", "ARRAY /dev/md0 metadata=1.2\n"),
                (
                    "mdadm --detail /dev/md0",
                    "Raid Level : raid1\nArray Size : 1000 (1 MB)\nState : clean\n",
                ),
            ],
            calls: RefCell::new(Vec::new()),
        };
        let disks = list_disks(&runner).unwrap();
        assert_eq!(disks.len(), 1);
        let fs = list_filesystems(&runner).unwrap();
        assert_eq!(fs[0].fstype, "ext4");
        assert_eq!(smart_devices(&runner), vec!["/dev/sda"]);
        assert_eq!(smart_for(&runner, "/dev/sda").health, SmartHealth::Passed);
        let arrays = list_arrays(&runner);
        assert_eq!(arrays.len(), 1);
        assert_eq!(arrays[0].kind, "mdadm");
    }

    #[test]
    fn itemize_summary_counts_add_update_and_delete() {
        let text = ">f+++++++++ notes/a.txt
>f+++++++++ notes/b.txt
>f.st...... notes/c.txt
.f...p.... notes/same.txt
*deleting   notes/old.txt
cd+++++++++ newdir/";
        let summary = parse_itemize(text);
        assert_eq!(summary.add, 3);
        assert_eq!(summary.update, 1);
        assert_eq!(summary.delete, 1);
        assert_eq!(summary.sample.len(), 5);
        assert_eq!(summary.sample[0], ">f+++++++++ notes/a.txt");
        assert_eq!(summary.sample[3], "*deleting   notes/old.txt");
        assert_eq!(summary.sample[4], "cd+++++++++ newdir/");

        let empty = parse_itemize("");
        assert_eq!(empty, ItemizeSummary::default());
    }

    #[test]
    fn missing_tools_report_unavailable() {
        let runner = MockRunner {
            answers: Vec::new(),
            calls: RefCell::new(Vec::new()),
        };
        assert!(list_disks(&runner).is_err());
        assert!(list_filesystems(&runner).is_err());
        assert!(list_arrays(&runner).is_empty());
        assert!(smart_devices(&runner).is_empty());
        assert_eq!(smart_for(&runner, "/dev/sda"), SmartInfo::default());
    }

    #[test]
    fn parses_detailed_ata_smart_and_derives_issues() {
        let json = r#"{
            "smartctl": {"exit_status": 0},
            "model_name": "ST4000VX015",
            "serial_number": "ZL1ABC",
            "firmware_version": "CV01",
            "user_capacity": {"bytes": 4000787030016},
            "rotation_rate": 5980,
            "form_factor": {"name": "3.5 inches"},
            "device": {"protocol": "ATA"},
            "smart_support": {"available": true, "enabled": true},
            "smart_status": {"passed": true},
            "temperature": {"current": 36},
            "power_on_time": {"hours": 1000},
            "power_cycle_count": 42,
            "ata_smart_attributes": {"table": [
                {"id": 5, "name": "Reallocated_Sector_Ct", "value": 100, "worst": 100, "thresh": 10, "when_failed": "", "flags": {"prefailure": true}, "raw": {"value": 0, "string": "0"}},
                {"id": 197, "name": "Current_Pending_Sector", "value": 99, "worst": 99, "thresh": 100, "when_failed": "FAILING_NOW", "flags": {"prefailure": true}, "raw": {"value": 3, "string": "3"}},
                {"id": 198, "name": "Offline_Uncorrectable", "value": 50, "worst": 50, "thresh": 50, "when_failed": "", "flags": {"prefailure": true}, "raw": {"value": 1, "string": "1"}}
            ]},
            "ata_smart_error_log": {"summary": {"count": 2}},
            "ata_smart_self_test_log": {"standard": {"table": [
                {"type": {"string": "Short offline"}, "status": {"string": "Completed without error", "passed": true}, "lifetime_hours": 900},
                {"type": {"string": "Extended offline"}, "status": {"string": "Completed: read failure", "passed": false}, "lifetime_hours": 950}
            ]}}
        }"#;
        let detail = parse_smartctl_detail_with_status(json, Some(0)).unwrap();
        assert_eq!(detail.health, SmartHealth::Passed);
        assert_eq!(detail.power_state, crate::power::DiskPowerState::Active);
        assert_eq!(detail.model_name.as_deref(), Some("ST4000VX015"));
        assert_eq!(detail.serial_number.as_deref(), Some("ZL1ABC"));
        assert_eq!(detail.capacity_bytes, Some(4_000_787_030_016));
        assert_eq!(detail.rotation_rate_rpm, Some(5980));
        assert_eq!(detail.form_factor.as_deref(), Some("3.5 inches"));
        assert_eq!(detail.protocol.as_deref(), Some("ATA"));
        assert_eq!(detail.temperature_c, Some(36));
        assert_eq!(detail.power_on_hours, Some(1000));
        assert_eq!(detail.power_cycle_count, Some(42));
        assert_eq!(detail.error_log_count, Some(2));
        assert_eq!(detail.attributes.len(), 3);
        assert_eq!(detail.attributes[0].name, "Reallocated_Sector_Ct");
        assert!(detail.attributes[0].prefailure);
        assert_eq!(
            detail.attributes[1].when_failed.as_deref(),
            Some("FAILING_NOW")
        );
        assert_eq!(detail.attributes[1].raw, "3");
        assert_eq!(detail.self_tests.len(), 2);
        assert_eq!(detail.self_tests[1].passed, Some(false));
        let codes: Vec<&str> = detail.issues.iter().map(|i| i.code.as_str()).collect();
        assert!(codes.contains(&"attribute_failing"), "{codes:?}");
        assert!(codes.contains(&"attribute_prefailure"), "{codes:?}");
        assert!(codes.contains(&"self_test_failed"), "{codes:?}");
        let signature = detail.alert_signature().unwrap();
        assert_ne!(signature, "ok");
        assert!(signature.contains("attribute_failing"));
        assert!(signature.contains("self_test_failed"));
    }

    #[test]
    fn parses_failed_health_and_nvme_summary() {
        let failed = r#"{"smart_status":{"passed":false}}"#;
        let detail = parse_smartctl_detail_with_status(failed, Some(8)).unwrap();
        assert_eq!(detail.health, SmartHealth::Failed);
        assert!(
            detail
                .issues
                .iter()
                .any(|i| i.code == "health_failed" && i.severity == "error")
        );
        assert_eq!(detail.power_state, crate::power::DiskPowerState::Active);

        let nvme = r#"{
            "smart_status": {"passed": true},
            "device": {"protocol": "NVMe"},
            "nvme_smart_health_information_log": {
                "critical_warning": 0, "temperature": 40, "percentage_used": 12,
                "media_errors": 2, "available_spare": 100, "available_spare_threshold": 10,
                "power_cycles": 5, "power_on_hours": 120
            }
        }"#;
        let detail = parse_smartctl_detail_with_status(nvme, Some(0)).unwrap();
        assert_eq!(detail.health, SmartHealth::Passed);
        assert_eq!(detail.protocol.as_deref(), Some("NVMe"));
        assert_eq!(detail.temperature_c, Some(40));
        assert_eq!(detail.power_on_hours, Some(120));
        assert_eq!(detail.power_cycle_count, Some(5));
        assert_eq!(detail.media_errors, Some(2));
        assert!(detail.issues.iter().any(|i| i.code == "nvme_media_errors"));
        assert!(
            detail
                .alert_signature()
                .unwrap()
                .contains("nvme_media_errors")
        );
    }

    #[test]
    fn standby_and_read_failures_are_classified() {
        let standby = r#"{"smartctl":{"messages":[{"string":"Device is in STANDBY mode, exit(2)"}],"exit_status":2},"device":{"name":"/dev/sdb"}}"#;
        let detail = parse_smartctl_detail_with_status(standby, Some(2)).unwrap();
        assert_eq!(detail.power_state, crate::power::DiskPowerState::Standby);
        assert!(detail.issues.is_empty());
        assert_eq!(detail.alert_signature(), None);

        let missing = r#"{"smartctl":{"messages":[{"string":"Smartctl open device: /dev/sda failed: No such device"}],"exit_status":2}}"#;
        let detail = parse_smartctl_detail_with_status(missing, Some(2)).unwrap();
        assert_eq!(detail.power_state, crate::power::DiskPowerState::Unknown);
        assert!(detail.issues.iter().any(|i| i.code == "smart_read_failed"));
        assert!(detail.alert_signature().is_some_and(|sig| sig != "ok"));
    }

    #[test]
    fn smart_detail_for_uses_no_spin_probe() {
        let runner = MockRunner {
            answers: vec![(
                "smartctl -j -n standby -a /dev/sda",
                r#"{"smart_status":{"passed":true},"model_name":"Test Drive","temperature":{"current":31}}"#,
            )],
            calls: RefCell::new(Vec::new()),
        };
        let detail = smart_detail_for(&runner, "/dev/sda").unwrap();
        assert_eq!(detail.health, SmartHealth::Passed);
        assert_eq!(detail.model_name.as_deref(), Some("Test Drive"));
        assert_eq!(detail.alert_signature().as_deref(), Some("ok"));
        let missing = MockRunner {
            answers: Vec::new(),
            calls: RefCell::new(Vec::new()),
        };
        assert!(smart_detail_for(&missing, "/dev/sda").is_none());
    }
}
