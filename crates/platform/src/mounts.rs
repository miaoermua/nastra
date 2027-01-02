//! Mounting and unmounting filesystems (`docs/api.md` "挂载与卸载").
//!
//! Mounting a filesystem necessarily goes through the `mount(8)` and
//! `umount(8)` commands from util-linux: Nastra never calls `mount(2)`
//! itself, and it verifies the result with `findmnt --json` instead of
//! trusting the exit status alone. Every parser and argv builder here is a
//! pure function over tool output so it stays unit-testable without the
//! commands installed; the `*_device` / `umount_at` helpers run through an
//! injected [`CommandRunner`], and [`MountHost`] is the seam the web layer
//! talks to (production: [`SystemMountHost`], tests: a mock).
//!
//! Recorded decision (docs/api.md): mounts are **temporary**. Nastra never
//! writes `/etc/fstab`, so a mount is gone after an unmount or a reboot.
//! Mount points live directly under [`MOUNT_ROOT`] (`/mnt/<name>`), one path
//! component, chosen by the user or derived from the device label/UUID.

use crate::capability::{CommandResult, CommandRunner, SystemRunner};
use crate::storage::{FilesystemInfo, base_device, clean, parse_findmnt};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Every mount point Nastra creates lives directly under this directory.
pub const MOUNT_ROOT: &str = "/mnt";

/// Upper bound for one `mount`/`umount` command: a slow device (spun-up USB
/// disk, network filesystem) can take a while, but a hung command must not
/// block the request forever.
pub const MOUNT_COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

/// Longest accepted mount point name (`/mnt/<name>`).
pub const MAX_MOUNT_NAME_LEN: usize = 64;

/// Longest accepted device path.
pub const MAX_DEVICE_LEN: usize = 256;

/// Mount options Nastra is willing to pass through (`docs/api.md`). Anything
/// else is refused instead of being forwarded blindly to `mount -o`.
pub const ALLOWED_MOUNT_OPTIONS: [&str; 11] = [
    "ro",
    "rw",
    "noatime",
    "nodiratime",
    "noexec",
    "nosuid",
    "nodev",
    "sync",
    "async",
    "relatime",
    "lazytime",
];

/// A block device as `lsblk` reports it, with the fields the mount policy
/// needs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MountDevice {
    pub device: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fstype: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uuid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mountpoint: Option<String>,
}

// --- lsblk -----------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct MountRow {
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    fstype: Option<String>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    uuid: Option<String>,
    #[serde(default)]
    mountpoint: Option<String>,
    #[serde(default)]
    children: Vec<MountRow>,
}

#[derive(Debug, Deserialize)]
struct LsblkMountOutput {
    #[serde(default)]
    blockdevices: Vec<MountRow>,
}

fn walk_mount_devices(row: &MountRow, out: &mut Vec<MountDevice>) {
    if let Some(device) = clean(row.path.as_deref()) {
        out.push(MountDevice {
            device,
            fstype: clean(row.fstype.as_deref()),
            label: clean(row.label.as_deref()),
            uuid: clean(row.uuid.as_deref()),
            // `[SWAP]` is a pseudo mount point lsblk prints for swap devices.
            mountpoint: clean(row.mountpoint.as_deref()).filter(|m| m != "[SWAP]"),
        });
    }
    for child in &row.children {
        walk_mount_devices(child, out);
    }
}

/// Parse `lsblk --json -b -o PATH,FSTYPE,LABEL,UUID,MOUNTPOINT,TYPE`.
///
/// The tree is flattened depth-first (disk → partition → LVM/crypt children)
/// and only rows that carry a `path` are kept; the caller looks devices up
/// by path, so `type` is not needed here.
pub fn parse_lsblk_entries(text: &str) -> Result<Vec<MountDevice>, String> {
    let parsed: LsblkMountOutput =
        serde_json::from_str(text).map_err(|e| format!("invalid lsblk json: {e}"))?;
    let mut out = Vec::new();
    for row in &parsed.blockdevices {
        walk_mount_devices(row, &mut out);
    }
    Ok(out)
}

// --- commands --------------------------------------------------------------

fn run_raw(runner: &dyn CommandRunner, args: &[&str]) -> CommandResult {
    let owned: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    runner.run(args[0], &owned[1..], MOUNT_COMMAND_TIMEOUT)
}

fn run(runner: &dyn CommandRunner, args: &[&str]) -> Option<String> {
    match run_raw(runner, args) {
        CommandResult::Succeeded(stdout) => Some(String::from_utf8_lossy(&stdout).into_owned()),
        _ => None,
    }
}

/// Look one device up in the full `lsblk` listing.
///
/// The listing is taken without a device argument on purpose: a device that
/// does not exist is `Ok(None)`, while a missing or unusable `lsblk` is an
/// `Err` with a short reason.
pub fn inspect_device(
    runner: &dyn CommandRunner,
    device: &str,
) -> Result<Option<MountDevice>, String> {
    let out = run(
        runner,
        &[
            "lsblk",
            "--json",
            "-b",
            "-o",
            "PATH,FSTYPE,LABEL,UUID,MOUNTPOINT,TYPE",
        ],
    )
    .ok_or_else(|| "lsblk is not available".to_string())?;
    let entries = parse_lsblk_entries(&out)?;
    Ok(entries.into_iter().find(|entry| entry.device == device))
}

/// The filesystem mounted at exactly `mountpoint`, from the full
/// `findmnt --json -b -o TARGET,SOURCE,FSTYPE,SIZE,USED` listing.
pub fn mounted_at(
    runner: &dyn CommandRunner,
    mountpoint: &str,
) -> Result<Option<FilesystemInfo>, String> {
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
    let entries = parse_findmnt(&out)?;
    Ok(entries
        .into_iter()
        .find(|filesystem| filesystem.mountpoint == mountpoint))
}

/// Whether two device paths name the same device. A btrfs subvolume source
/// looks like `/dev/sda1[/sub]`, which still refers to `/dev/sda1`.
pub fn same_device(source: &str, device: &str) -> bool {
    base_device(source) == base_device(device)
}

/// Whether `device` is the source of the filesystem mounted at `mountpoint`
/// according to `findmnt`.
pub fn verify_mounted(
    runner: &dyn CommandRunner,
    device: &str,
    mountpoint: &str,
) -> Result<bool, String> {
    Ok(mounted_at(runner, mountpoint)?
        .map(|filesystem| same_device(&filesystem.device, device))
        .unwrap_or(false))
}

/// **Privileged:** changes system state and is executed by `nastra-agent`
/// over its socket; `nastra-web` never calls it directly.
///
/// Run `mount -t <fstype> -o <options> -- <device> <mountpoint>`.
///
/// The `--` separator keeps a device or mount point that starts with `-`
/// from being read as an option. An empty option list falls back to `rw` so
/// the argv never carries an empty `-o` value.
pub fn mount_device(
    runner: &dyn CommandRunner,
    device: &str,
    mountpoint: &str,
    fstype: &str,
    options: &[String],
) -> Result<(), String> {
    let joined = if options.is_empty() {
        "rw".to_string()
    } else {
        options.join(",")
    };
    match run_raw(
        runner,
        &[
            "mount", "-t", fstype, "-o", &joined, "--", device, mountpoint,
        ],
    ) {
        CommandResult::Succeeded(_) => Ok(()),
        // The runner captures stdout only, so stderr (where mount explains
        // the refusal) is not available here; the message stays generic.
        CommandResult::Failed => Err(format!("mount failed for {device} at {mountpoint}")),
        CommandResult::TimedOut => Err(format!("mount timed out for {device} at {mountpoint}")),
    }
}

/// **Privileged:** changes system state and is executed by `nastra-agent`
/// over its socket; `nastra-web` never calls it directly.
///
/// Run `umount -- <mountpoint>`.
pub fn umount_at(runner: &dyn CommandRunner, mountpoint: &str) -> Result<(), String> {
    match run_raw(runner, &["umount", "--", mountpoint]) {
        CommandResult::Succeeded(_) => Ok(()),
        CommandResult::Failed => Err("umount failed (the mount point may be busy)".to_string()),
        CommandResult::TimedOut => {
            Err("umount timed out (the mount point may be busy)".to_string())
        }
    }
}

// --- mount point policy ----------------------------------------------------

/// Turn a device label or UUID into a single safe path component.
///
/// ASCII letters, digits, `-`, `_` and `.` are kept; every other character
/// (whitespace, punctuation, any non-ASCII label) becomes `-`, runs collapse,
/// and leading/trailing `-`/`.` are trimmed. Returns `None` when nothing
/// usable is left (so a label like `数据` falls back to the UUID or the
/// device name).
pub fn sanitize_mount_name(raw: &str) -> Option<String> {
    let mapped: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let mut collapsed = String::with_capacity(mapped.len());
    for c in mapped.chars() {
        if c == '-' && collapsed.ends_with('-') {
            continue;
        }
        collapsed.push(c);
    }
    let trimmed = collapsed.trim_matches(|c| c == '-' || c == '.');
    let capped: String = trimmed.chars().take(MAX_MOUNT_NAME_LEN).collect();
    let name = capped.trim_matches(|c| c == '-' || c == '.');
    if name.is_empty() || name == "." || name == ".." {
        return None;
    }
    Some(name.to_string())
}

/// Default mount point for a device: `/mnt/<label>`, else `/mnt/<uuid>`,
/// else `/mnt/<device basename>` (e.g. `/mnt/sdb1`).
pub fn default_mountpoint(device: &MountDevice) -> String {
    let name = device
        .label
        .as_deref()
        .and_then(sanitize_mount_name)
        .or_else(|| device.uuid.as_deref().and_then(sanitize_mount_name))
        .or_else(|| {
            device
                .device
                .rsplit('/')
                .next()
                .and_then(sanitize_mount_name)
        })
        .unwrap_or_else(|| "volume".to_string());
    format!("{MOUNT_ROOT}/{name}")
}

/// Whether `name` is a valid single mount point path component.
fn valid_mount_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_MOUNT_NAME_LEN
        && name != "."
        && name != ".."
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// Validate an explicit mount point: exactly `/mnt/<name>`, one path
/// component, no trailing slash, no nested paths and no other root.
pub fn validate_mountpoint(path: &str) -> Result<(), String> {
    let Some(name) = path.strip_prefix("/mnt/") else {
        return Err(format!("mount point must be {MOUNT_ROOT}/<name>"));
    };
    if name.contains('/') {
        return Err("mount point must be a single path component".to_string());
    }
    if !valid_mount_name(name) {
        return Err(format!(
            "mount point name must be 1-{MAX_MOUNT_NAME_LEN} characters of [A-Za-z0-9._-]"
        ));
    }
    Ok(())
}

/// Validate a device path: under `/dev/`, no `..`, no trailing slash. Allows
/// `/dev/sdb1`, `/dev/mapper/vg-lv` and `/dev/disk/by-uuid/...`.
pub fn validate_device(device: &str) -> Result<(), String> {
    if !device.starts_with("/dev/") {
        return Err("device must be a path under /dev/".to_string());
    }
    if device.len() > MAX_DEVICE_LEN {
        return Err(format!("device path is longer than {MAX_DEVICE_LEN} bytes"));
    }
    if device.ends_with('/') || device.len() == "/dev/".len() {
        return Err("device must name a device node under /dev/".to_string());
    }
    if device.contains("..") {
        return Err("device must not contain '..'".to_string());
    }
    if !device
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '/'))
    {
        return Err("device contains unsupported characters".to_string());
    }
    Ok(())
}

/// Normalize the requested mount options against the whitelist.
///
/// An empty list becomes `["rw"]`; unknown tokens and `ro` together with
/// `rw` are refused; when neither `ro` nor `rw` is given, `rw` is appended.
/// The caller's order is otherwise preserved and duplicates are dropped.
pub fn normalize_mount_options(options: &[String]) -> Result<Vec<String>, String> {
    if options.is_empty() {
        return Ok(vec!["rw".to_string()]);
    }
    let mut out: Vec<String> = Vec::with_capacity(options.len() + 1);
    for raw in options {
        let token = raw.trim();
        if token.is_empty() {
            return Err("mount option must not be empty".to_string());
        }
        if !ALLOWED_MOUNT_OPTIONS.contains(&token) {
            return Err(format!("unsupported mount option: {token}"));
        }
        if out.iter().any(|existing| existing == token) {
            continue;
        }
        out.push(token.to_string());
    }
    let read_only = out.iter().any(|o| o == "ro");
    let read_write = out.iter().any(|o| o == "rw");
    if read_only && read_write {
        return Err("mount options ro and rw are mutually exclusive".to_string());
    }
    if !read_only && !read_write {
        out.push("rw".to_string());
    }
    Ok(out)
}

// --- privileges ------------------------------------------------------------

/// Bit position of `CAP_SYS_ADMIN` in the capability masks of
/// `/proc/self/status`; mounting needs it.
const CAP_SYS_ADMIN_BIT: u32 = 21;

/// Whether `/proc/self/status` text describes a process that can mount:
/// effective uid 0 **and** `CAP_SYS_ADMIN` in `CapEff`. A root process in a
/// container without the capability gets `false` (and vice versa).
pub fn parse_proc_status_privilege(text: &str) -> bool {
    let mut effective_uid: Option<u32> = None;
    let mut cap_eff: Option<u64> = None;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            // `Uid: real effective saved fs` — the second number is effective.
            effective_uid = rest
                .split_whitespace()
                .nth(1)
                .and_then(|value| value.parse::<u32>().ok());
        } else if let Some(rest) = line.strip_prefix("CapEff:") {
            cap_eff = u64::from_str_radix(rest.trim(), 16).ok();
        }
    }
    match (effective_uid, cap_eff) {
        (Some(uid), Some(caps)) => uid == 0 && caps & (1 << CAP_SYS_ADMIN_BIT) != 0,
        _ => false,
    }
}

/// Whether this process may mount filesystems. Reads `/proc/self/status` on
/// Linux; always false elsewhere (development hosts).
pub fn has_mount_privilege() -> bool {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/self/status")
            .map(|text| parse_proc_status_privilege(&text))
            .unwrap_or(false)
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

// --- host seam -------------------------------------------------------------

/// State of a mount point directory on the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirState {
    /// Nothing exists at the path yet.
    Missing,
    /// A directory exists and is empty.
    EmptyDir,
    /// A directory exists and holds entries (mounting over it would hide them).
    NonEmptyDir,
    /// Something exists but it is not a directory.
    NotADirectory,
}

/// The host seam for mount operations. Production uses [`SystemMountHost`];
/// tests inject a mock so no real `mount` runs.
pub trait MountHost: Send + Sync {
    fn inspect_device(&self, device: &str) -> Result<Option<MountDevice>, String>;
    fn mounted_at(&self, mountpoint: &str) -> Result<Option<FilesystemInfo>, String>;
    fn privileged(&self) -> bool;
    fn dir_state(&self, path: &str) -> DirState;
    fn create_dir(&self, path: &str) -> Result<(), String>;
    fn remove_dir(&self, path: &str) -> Result<(), String>;
    fn mount(
        &self,
        device: &str,
        mountpoint: &str,
        fstype: &str,
        options: &[String],
    ) -> Result<(), String>;
    fn umount(&self, mountpoint: &str) -> Result<(), String>;
}

/// Real host: util-linux commands through [`SystemRunner`], directories
/// through `std::fs`.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemMountHost;

impl MountHost for SystemMountHost {
    fn inspect_device(&self, device: &str) -> Result<Option<MountDevice>, String> {
        self::inspect_device(&SystemRunner, device)
    }

    fn mounted_at(&self, mountpoint: &str) -> Result<Option<FilesystemInfo>, String> {
        self::mounted_at(&SystemRunner, mountpoint)
    }

    fn privileged(&self) -> bool {
        has_mount_privilege()
    }

    fn dir_state(&self, path: &str) -> DirState {
        let meta = match std::fs::metadata(path) {
            Ok(meta) => meta,
            Err(_) => return DirState::Missing,
        };
        if !meta.is_dir() {
            return DirState::NotADirectory;
        }
        match std::fs::read_dir(path) {
            Ok(mut entries) => {
                if entries.next().is_some() {
                    DirState::NonEmptyDir
                } else {
                    DirState::EmptyDir
                }
            }
            Err(_) => DirState::NotADirectory,
        }
    }

    fn create_dir(&self, path: &str) -> Result<(), String> {
        std::fs::create_dir_all(path).map_err(|e| format!("cannot create {path}: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755));
        }
        Ok(())
    }

    fn remove_dir(&self, path: &str) -> Result<(), String> {
        std::fs::remove_dir(path).map_err(|e| format!("cannot remove {path}: {e}"))
    }

    fn mount(
        &self,
        device: &str,
        mountpoint: &str,
        fstype: &str,
        options: &[String],
    ) -> Result<(), String> {
        mount_device(&SystemRunner, device, mountpoint, fstype, options)
    }

    fn umount(&self, mountpoint: &str) -> Result<(), String> {
        umount_at(&SystemRunner, mountpoint)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capability::CommandRunner;
    use std::cell::RefCell;

    struct MockRunner {
        answers: Vec<(&'static str, &'static str)>,
        calls: RefCell<Vec<String>>,
        outcome: Option<CommandResult>,
    }

    impl MockRunner {
        fn new(answers: &[(&'static str, &'static str)]) -> Self {
            Self {
                answers: answers.to_vec(),
                calls: RefCell::new(Vec::new()),
                outcome: None,
            }
        }

        /// Runner whose every command fails (or times out) instead of
        /// answering: used for the mount/umount failure paths.
        fn failing(outcome: CommandResult) -> Self {
            Self {
                answers: Vec::new(),
                calls: RefCell::new(Vec::new()),
                outcome: Some(outcome),
            }
        }

        fn calls(&self) -> Vec<String> {
            self.calls.borrow().clone()
        }
    }

    impl CommandRunner for MockRunner {
        fn run(&self, command: &str, args: &[String], _timeout: Duration) -> CommandResult {
            let joined = format!("{command} {}", args.join(" "));
            self.calls.borrow_mut().push(joined.clone());
            if let Some(outcome) = &self.outcome {
                return outcome.clone();
            }
            for (prefix, output) in &self.answers {
                if joined.starts_with(prefix) {
                    return CommandResult::Succeeded(output.as_bytes().to_vec());
                }
            }
            CommandResult::Failed
        }
    }

    const LSBLK_JSON: &str = r#"{
        "blockdevices": [
            {"path": "/dev/sda", "fstype": null, "label": null, "uuid": null,
             "mountpoint": null, "type": "disk",
             "children": [
                 {"path": "/dev/sda1", "fstype": "ext4", "label": "data",
                  "uuid": "11111111-2222-3333-4444-555555555555",
                  "mountpoint": null, "type": "part"},
                 {"path": "/dev/sda2", "fstype": null, "label": null, "uuid": null,
                  "mountpoint": "[SWAP]", "type": "part"}
             ]},
            {"path": "/dev/mapper/vg-data", "fstype": "xfs", "label": null,
             "uuid": "aaaa-bbbb", "mountpoint": "/srv", "type": "lvm"}
        ]
    }"#;

    #[test]
    fn parses_nested_lsblk_entries() {
        let entries = parse_lsblk_entries(LSBLK_JSON).unwrap();
        let paths: Vec<&str> = entries.iter().map(|e| e.device.as_str()).collect();
        assert_eq!(
            paths,
            vec!["/dev/sda", "/dev/sda1", "/dev/sda2", "/dev/mapper/vg-data"]
        );
        // Disk: no filesystem, no label.
        assert!(entries[0].fstype.is_none());
        assert!(entries[0].label.is_none());
        // Partition with label + uuid, not mounted.
        let data = &entries[1];
        assert_eq!(data.fstype.as_deref(), Some("ext4"));
        assert_eq!(data.label.as_deref(), Some("data"));
        assert_eq!(
            data.uuid.as_deref(),
            Some("11111111-2222-3333-4444-555555555555")
        );
        assert!(data.mountpoint.is_none());
        // Swap's pseudo mount point is not a real mount point.
        assert!(entries[2].mountpoint.is_none());
        // LVM volume mounted at /srv, no label.
        assert_eq!(entries[3].mountpoint.as_deref(), Some("/srv"));
        assert!(entries[3].label.is_none());
    }

    #[test]
    fn lsblk_entries_reject_broken_json_and_skip_rows_without_path() {
        assert!(parse_lsblk_entries("not json").is_err());
        assert!(parse_lsblk_entries("{}").unwrap().is_empty());
        let entries = parse_lsblk_entries(
            r#"{"blockdevices":[{"name":"sda","type":"disk","children":[
                {"path":"/dev/sda1","fstype":"ext4"}]}]}"#,
        )
        .unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].device, "/dev/sda1");
    }

    #[test]
    fn inspect_device_finds_known_and_missing_devices() {
        let runner = MockRunner::new(&[("lsblk --json", LSBLK_JSON)]);
        let found = inspect_device(&runner, "/dev/sda1").unwrap().unwrap();
        assert_eq!(found.fstype.as_deref(), Some("ext4"));
        assert_eq!(found.label.as_deref(), Some("data"));
        // Unknown device: Ok(None), not an error.
        assert!(inspect_device(&runner, "/dev/sdz9").unwrap().is_none());
        // The full listing is requested (no device argument).
        assert_eq!(
            runner.calls(),
            vec!["lsblk --json -b -o PATH,FSTYPE,LABEL,UUID,MOUNTPOINT,TYPE"; 2]
        );
    }

    #[test]
    fn inspect_device_reports_missing_lsblk() {
        let runner = MockRunner::failing(CommandResult::Failed);
        let reason = inspect_device(&runner, "/dev/sda1").unwrap_err();
        assert!(reason.contains("lsblk"), "{reason}");
        let runner = MockRunner::new(&[("lsblk --json", "garbage")]);
        assert!(
            inspect_device(&runner, "/dev/sda1")
                .unwrap_err()
                .contains("lsblk json")
        );
    }

    const FINDMNT_JSON: &str = r#"{
        "filesystems": [
            {"target": "/", "source": "/dev/sda2", "fstype": "ext4", "size": "100", "used": "10"},
            {"target": "/mnt/data", "source": "/dev/sdb1", "fstype": "ext4", "size": "200", "used": "20"}
        ]
    }"#;

    #[test]
    fn mounted_at_finds_the_exact_mountpoint() {
        let runner = MockRunner::new(&[("findmnt --json", FINDMNT_JSON)]);
        let mounted = mounted_at(&runner, "/mnt/data").unwrap().unwrap();
        assert_eq!(mounted.device, "/dev/sdb1");
        assert_eq!(mounted.fstype, "ext4");
        assert!(mounted.mounted);
        // Only an exact match counts: /mnt/data2 is not /mnt/data.
        assert!(mounted_at(&runner, "/mnt/data2").unwrap().is_none());
        assert!(mounted_at(&runner, "/mnt").unwrap().is_none());
    }

    #[test]
    fn mounted_at_reports_missing_findmnt() {
        let runner = MockRunner::failing(CommandResult::Failed);
        let reason = mounted_at(&runner, "/mnt/data").unwrap_err();
        assert!(reason.contains("findmnt"), "{reason}");
        let runner = MockRunner::new(&[("findmnt --json", "nope")]);
        assert!(
            mounted_at(&runner, "/mnt/data")
                .unwrap_err()
                .contains("findmnt json")
        );
    }

    #[test]
    fn verify_mounted_accepts_btrfs_subvolume_sources() {
        let json = r#"{"filesystems":[
            {"target":"/mnt/data","source":"/dev/sdb1[/subvol]","fstype":"btrfs",
             "size":"100","used":"10"}]}"#;
        let runner = MockRunner::new(&[("findmnt --json", json)]);
        assert!(verify_mounted(&runner, "/dev/sdb1", "/mnt/data").unwrap());
        assert!(!verify_mounted(&runner, "/dev/sdc1", "/mnt/data").unwrap());
        // Wrong mount point: not verified.
        assert!(!verify_mounted(&runner, "/dev/sdb1", "/mnt/other").unwrap());
    }

    #[test]
    fn verify_mounted_false_when_nothing_is_mounted() {
        let runner = MockRunner::new(&[("findmnt --json", FINDMNT_JSON)]);
        assert!(!verify_mounted(&runner, "/dev/sdb1", "/mnt/absent").unwrap());
    }

    #[test]
    fn mount_device_runs_the_documented_argv() {
        let runner = MockRunner::new(&[("mount", "")]);
        let options = vec!["noatime".to_string(), "rw".to_string()];
        mount_device(&runner, "/dev/sdb1", "/mnt/data", "ext4", &options).unwrap();
        assert_eq!(
            runner.calls(),
            vec!["mount -t ext4 -o noatime,rw -- /dev/sdb1 /mnt/data"]
        );
    }

    #[test]
    fn mount_device_defaults_to_rw_without_options() {
        let runner = MockRunner::new(&[("mount", "")]);
        mount_device(&runner, "/dev/sdb1", "/mnt/data", "ext4", &[]).unwrap();
        assert_eq!(
            runner.calls(),
            vec!["mount -t ext4 -o rw -- /dev/sdb1 /mnt/data"]
        );
    }

    #[test]
    fn umount_at_runs_the_documented_argv() {
        let runner = MockRunner::new(&[("umount", "")]);
        umount_at(&runner, "/mnt/data").unwrap();
        assert_eq!(runner.calls(), vec!["umount -- /mnt/data"]);
    }

    #[test]
    fn mount_and_umount_failures_map_to_short_messages() {
        let runner = MockRunner::failing(CommandResult::Failed);
        let reason = mount_device(&runner, "/dev/sdb1", "/mnt/data", "ext4", &[]).unwrap_err();
        assert!(reason.contains("mount failed"), "{reason}");
        let reason = umount_at(&runner, "/mnt/data").unwrap_err();
        assert!(reason.contains("umount failed"), "{reason}");
        assert!(reason.contains("busy"), "{reason}");

        let runner = MockRunner::failing(CommandResult::TimedOut);
        assert!(
            mount_device(&runner, "/dev/sdb1", "/mnt/data", "ext4", &[])
                .unwrap_err()
                .contains("timed out")
        );
        assert!(
            umount_at(&runner, "/mnt/data")
                .unwrap_err()
                .contains("timed out")
        );
    }

    fn device(device: &str, label: Option<&str>, uuid: Option<&str>) -> MountDevice {
        MountDevice {
            device: device.to_string(),
            fstype: Some("ext4".to_string()),
            label: label.map(str::to_string),
            uuid: uuid.map(str::to_string),
            mountpoint: None,
        }
    }

    #[test]
    fn default_mountpoint_prefers_label_then_uuid_then_device_name() {
        // Label with a space is sanitized into a single path component.
        assert_eq!(
            default_mountpoint(&device("/dev/sdb1", Some("My Disk"), Some("uuid-1"))),
            "/mnt/My-Disk"
        );
        // A non-ASCII label sanitizes to nothing, so the UUID is used.
        assert_eq!(
            default_mountpoint(&device("/dev/sdb1", Some("数据"), Some("1234-abcd"))),
            "/mnt/1234-abcd"
        );
        // No label and no UUID: the device basename.
        assert_eq!(
            default_mountpoint(&device("/dev/sdb1", None, None)),
            "/mnt/sdb1"
        );
        // Empty label strings behave like missing ones.
        assert_eq!(
            default_mountpoint(&device("/dev/mapper/vg-lv", Some("  "), None)),
            "/mnt/vg-lv"
        );
    }

    #[test]
    fn sanitize_mount_name_keeps_safe_characters_only() {
        assert_eq!(sanitize_mount_name("data"), Some("data".to_string()));
        assert_eq!(sanitize_mount_name("My Disk"), Some("My-Disk".to_string()));
        assert_eq!(
            sanitize_mount_name("  lots   of  space  "),
            Some("lots-of-space".to_string())
        );
        assert_eq!(sanitize_mount_name("a/b\\c:d"), Some("a-b-c-d".to_string()));
        assert_eq!(sanitize_mount_name(".."), None);
        assert_eq!(sanitize_mount_name("."), None);
        assert_eq!(sanitize_mount_name(""), None);
        assert_eq!(sanitize_mount_name("数据"), None);
        // Long names are capped, and the cap does not leave a trailing '-'.
        let long = sanitize_mount_name(&"a".repeat(200)).unwrap();
        assert_eq!(long.len(), MAX_MOUNT_NAME_LEN);
    }

    #[test]
    fn validate_mountpoint_accepts_only_mnt_children() {
        assert!(validate_mountpoint("/mnt/data").is_ok());
        assert!(validate_mountpoint("/mnt/vault").is_ok());
        assert!(validate_mountpoint("/mnt/My-Disk_1.0").is_ok());
        for bad in [
            "",
            "/mnt",
            "/mnt/",
            "/mnt/data/",
            "/mnt/data/sub",
            "/mnt/..",
            "/mnt/.",
            "/media/data",
            "/",
            "mnt/data",
            "/mnt/da ta",
            "/mnt/da:ta",
        ] {
            assert!(
                validate_mountpoint(bad).is_err(),
                "{bad} should be rejected"
            );
        }
        let too_long = format!("/mnt/{}", "a".repeat(MAX_MOUNT_NAME_LEN + 1));
        assert!(validate_mountpoint(&too_long).is_err());
    }

    #[test]
    fn validate_device_accepts_dev_paths_only() {
        for good in [
            "/dev/sdb1",
            "/dev/mapper/vg-lv",
            "/dev/disk/by-uuid/1234-abcd",
            "/dev/nvme0n1p1",
        ] {
            assert!(validate_device(good).is_ok(), "{good} should be accepted");
        }
        for bad in [
            "",
            "/dev",
            "/dev/",
            "/dev/sdb1/",
            "/dev/../etc/passwd",
            "/dev/disk/../sda",
            "sdb1",
            "/tmp/sdb1",
            "/dev/sd b1",
            "/dev/sdb1;rm",
        ] {
            assert!(validate_device(bad).is_err(), "{bad} should be rejected");
        }
        let too_long = format!("/dev/{}", "a".repeat(MAX_DEVICE_LEN));
        assert!(validate_device(&too_long).is_err());
    }

    #[test]
    fn normalize_mount_options_defaults_to_rw_and_rejects_unknown_tokens() {
        assert_eq!(
            normalize_mount_options(&[]).unwrap(),
            vec!["rw".to_string()]
        );
        assert_eq!(
            normalize_mount_options(&["noatime".to_string()]).unwrap(),
            vec!["noatime".to_string(), "rw".to_string()]
        );
        assert_eq!(
            normalize_mount_options(&["ro".to_string(), "noatime".to_string()]).unwrap(),
            vec!["ro".to_string(), "noatime".to_string()]
        );
        // Duplicates collapse, order is kept.
        assert_eq!(
            normalize_mount_options(&[
                "nodev".to_string(),
                "nosuid".to_string(),
                "nodev".to_string()
            ])
            .unwrap(),
            vec!["nodev".to_string(), "nosuid".to_string(), "rw".to_string()]
        );
        // Unknown tokens are refused rather than forwarded to mount -o.
        let reason = normalize_mount_options(&["defaults".to_string()]).unwrap_err();
        assert!(reason.contains("defaults"), "{reason}");
        assert!(normalize_mount_options(&["".to_string()]).is_err());
        // ro and rw together is a contradiction.
        let reason = normalize_mount_options(&["ro".to_string(), "rw".to_string()]).unwrap_err();
        assert!(reason.contains("ro") && reason.contains("rw"), "{reason}");
    }

    #[test]
    fn proc_status_privilege_requires_root_and_cap_sys_admin() {
        // Root with CAP_SYS_ADMIN (bit 21 = 0x200000) set.
        let root =
            "Name:\tnastra-web\nUid:\t0\t0\t0\t0\nGid:\t0\t0\t0\t0\nCapEff:\t000001ffffffffff\n";
        assert!(parse_proc_status_privilege(root));

        // Ordinary user: uid 1000, no capabilities.
        let user = "Name:\tnastra-web\nUid:\t1000\t1000\t1000\t1000\nCapEff:\t0000000000000000\n";
        assert!(!parse_proc_status_privilege(user));

        // Root in a container without CAP_SYS_ADMIN: mounting is refused.
        let capped = "Uid:\t0\t0\t0\t0\nCapEff:\t0000000000000000\n";
        assert!(!parse_proc_status_privilege(capped));
        // Exactly the CAP_SYS_ADMIN bit.
        let only_cap = "Uid:\t0\t0\t0\t0\nCapEff:\t0000000000200000\n";
        assert!(parse_proc_status_privilege(only_cap));
        // Root with a different capability but not CAP_SYS_ADMIN.
        let other_cap = "Uid:\t0\t0\t0\t0\nCapEff:\t0000000000100000\n";
        assert!(!parse_proc_status_privilege(other_cap));

        // Garbage and truncated text never grant privileges.
        assert!(!parse_proc_status_privilege(""));
        assert!(!parse_proc_status_privilege("nonsense\nmore nonsense\n"));
        assert!(!parse_proc_status_privilege("Uid:\t0\nCapEff:\tzzzz\n"));
        assert!(!parse_proc_status_privilege("Uid:\t0\t0\t0\t0\n"));
        assert!(!parse_proc_status_privilege("CapEff:\tffffffff\n"));
    }

    #[test]
    fn system_mount_host_reports_directory_state() {
        let root = std::env::temp_dir().join(format!("nastra-mounts-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let host = SystemMountHost;
        let missing = root.join("mnt").join("data");
        assert_eq!(
            host.dir_state(&missing.to_string_lossy()),
            DirState::Missing
        );

        host.create_dir(&missing.to_string_lossy()).unwrap();
        assert_eq!(
            host.dir_state(&missing.to_string_lossy()),
            DirState::EmptyDir
        );

        let file = missing.join("notes.txt");
        std::fs::write(&file, "x").unwrap();
        assert_eq!(
            host.dir_state(&missing.to_string_lossy()),
            DirState::NonEmptyDir
        );
        std::fs::remove_file(&file).unwrap();
        host.remove_dir(&missing.to_string_lossy()).unwrap();
        assert_eq!(
            host.dir_state(&missing.to_string_lossy()),
            DirState::Missing
        );

        let not_a_dir = root.join("plain-file");
        std::fs::write(&not_a_dir, "x").unwrap();
        assert_eq!(
            host.dir_state(&not_a_dir.to_string_lossy()),
            DirState::NotADirectory
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
