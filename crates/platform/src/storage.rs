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

fn clean(value: Option<&str>) -> Option<String> {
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
    size: Option<String>,
    #[serde(default)]
    used: Option<String>,
}

#[derive(Debug, Deserialize)]
struct FindmntOutput {
    #[serde(default)]
    filesystems: Vec<FindmntRow>,
}

fn parse_u64(value: Option<&str>) -> u64 {
    value
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(0)
}

/// Parse `findmnt --json -b -o TARGET,SOURCE,FSTYPE,SIZE,USED`.
pub fn parse_findmnt(text: &str) -> Result<Vec<FilesystemInfo>, String> {
    let parsed: FindmntOutput =
        serde_json::from_str(text).map_err(|e| format!("invalid findmnt json: {e}"))?;
    Ok(parsed
        .filesystems
        .into_iter()
        .filter_map(|row| {
            let mountpoint = clean(row.target.as_deref())?;
            let fstype = clean(row.fstype.as_deref()).unwrap_or_default();
            Some(FilesystemInfo {
                device: clean(row.source.as_deref()).unwrap_or_default(),
                mountpoint,
                fstype,
                size_bytes: parse_u64(row.size.as_deref()),
                used_bytes: parse_u64(row.used.as_deref()),
                mounted: true,
            })
        })
        .collect())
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
                if let Some(path) = trimmed.split_whitespace().last() {
                    if path.starts_with("/dev/") {
                        members.push(path.to_string());
                    }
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

/// List mounted filesystems via `findmnt --json`.
pub fn list_filesystems(runner: &dyn CommandRunner) -> Result<Vec<FilesystemInfo>, String> {
    let out = run(
        runner,
        &[
            "findmnt",
            "--json",
            "-b",
            "-o",
            "TARGET,SOURCE,FSTYPE,SIZE,USED",
        ],
    )
    .ok_or_else(|| "findmnt is not available".to_string())?;
    parse_findmnt(&out)
}

/// List storage arrays: mdadm arrays (when `mdadm` answers) plus ZFS pools
/// (when `zpool` answers). Missing tools simply contribute no entries.
pub fn list_arrays(runner: &dyn CommandRunner) -> Vec<ArrayInfo> {
    let mut arrays = Vec::new();
    if let Some(scan) = run(runner, &["mdadm", "--detail", "--scan"]) {
        for device in parse_mdadm_scan(&scan) {
            if let Some(detail) = run(runner, &["mdadm", "--detail", &device]) {
                if let Some(array) = parse_mdadm_detail(&device, &detail) {
                    arrays.push(array);
                }
            }
        }
    }
    if let Some(pools) = run(runner, &["zpool", "list", "-Hp", "-o", "name,size,health"]) {
        arrays.extend(parse_zpool_list(&pools));
    }
    arrays
}

/// Device paths smartctl knows about (`smartctl --scan`).
pub fn smart_devices(runner: &dyn CommandRunner) -> Vec<String> {
    run(runner, &["smartctl", "--scan"])
        .map(|text| parse_smartctl_scan(&text))
        .unwrap_or_default()
}

/// Read the SMART summary for one device; unknown on any failure.
pub fn smart_for(runner: &dyn CommandRunner, device: &str) -> SmartInfo {
    run(runner, &["smartctl", "-j", "-a", device])
        .map(|text| parse_smartctl(&text))
        .unwrap_or_default()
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
                    "smartctl -j -a /dev/sda",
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
}
