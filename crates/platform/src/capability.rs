//! Capability registry and runtime probes.
//!
//! This is the only crate allowed to know about distributions, package
//! managers, and OS-specific paths. Everywhere else uses namespaced capability
//! names such as `container.docker-api`.
//!
//! Runtime probes are authoritative; package mappings are informational and
//! are used only to tell the user which packages provide a missing capability.

use nastra_core::is_capability_name;
use serde::Deserialize;
use std::collections::HashMap;

/// How to detect a capability at runtime.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum ProbeKind {
    /// A Unix domain socket exists.
    UnixSocket { path: String },
    /// A filesystem path exists.
    Path { path: String },
    /// A command exists in `PATH` and succeeds with `--version` (or given args).
    Command {
        command: String,
        #[serde(default)]
        args: Vec<String>,
    },
}

/// Package names by distribution key, used for user-facing hints only.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct PackageHints {
    #[serde(default)]
    pub debian: Vec<String>,
    #[serde(default)]
    pub fedora: Vec<String>,
    #[serde(default)]
    pub arch: Vec<String>,
    #[serde(default)]
    pub opensuse: Vec<String>,
}

impl PackageHints {
    pub fn for_distro(&self, distro: &str) -> &[String] {
        match distro {
            "debian" | "ubuntu" => &self.debian,
            "fedora" => &self.fedora,
            "arch" => &self.arch,
            "opensuse" => &self.opensuse,
            _ => &[],
        }
    }
}

/// One capability entry in the registry.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Capability {
    pub name: String,
    pub probe: ProbeKind,
    #[serde(default)]
    pub packages: PackageHints,
    pub description: String,
}

/// Default timeout applied to command probes.
pub const COMMAND_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Outcome of evaluating a capability probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeOutcome {
    pub name: String,
    pub available: bool,
    /// Parsed probe output for command probes (trimmed stdout), e.g. the
    /// device list of `smartctl --scan`. `None` for socket/path probes and
    /// for probes that did not succeed.
    pub detail: Option<String>,
    /// Package names suggested when unavailable, resolved for the host distro.
    pub suggested_packages: Vec<String>,
}

/// Result of evaluating one probe, before names and package hints are added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeResult {
    pub available: bool,
    pub detail: Option<String>,
}

/// Evaluate a single probe against the host.
pub trait ProbeEvaluator {
    fn evaluate(&self, probe: &ProbeKind) -> ProbeResult;
}

/// Outcome of running a probe command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandResult {
    /// Command exited 0; payload is its stdout.
    Succeeded(Vec<u8>),
    /// Command exited non-zero, or could not be spawned.
    Failed,
    /// Command did not finish within the timeout and was killed.
    TimedOut,
}

/// Full outcome of one command run. Unlike [`CommandResult`] this keeps the
/// stdout and exit code even when the command exits non-zero, which tools like
/// `smartctl` rely on to report conditions (a standby disk exits 2 while still
/// printing a JSON body).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CommandOutput {
    pub stdout: Vec<u8>,
    /// Process exit code, or `None` when the command could not be spawned or
    /// was killed after timing out.
    pub code: Option<i32>,
    pub timed_out: bool,
}

/// Runs probe commands. Injected in tests to mock command output.
pub trait CommandRunner {
    fn run(&self, command: &str, args: &[String], timeout: std::time::Duration) -> CommandResult;

    /// Run a command and keep stdout plus the exit code regardless of success.
    /// The default derives from [`CommandRunner::run`], so simple test mocks
    /// only need to implement `run`.
    fn run_output(
        &self,
        command: &str,
        args: &[String],
        timeout: std::time::Duration,
    ) -> CommandOutput {
        match self.run(command, args, timeout) {
            CommandResult::Succeeded(stdout) => CommandOutput {
                stdout,
                code: Some(0),
                timed_out: false,
            },
            CommandResult::Failed => CommandOutput::default(),
            CommandResult::TimedOut => CommandOutput {
                stdout: Vec::new(),
                code: None,
                timed_out: true,
            },
        }
    }
}

/// Real runner: spawns the command, captures stdout, enforces the timeout.
#[derive(Debug, Default)]
pub struct SystemRunner;

impl CommandRunner for SystemRunner {
    fn run(&self, command: &str, args: &[String], timeout: std::time::Duration) -> CommandResult {
        let out = self.run_output(command, args, timeout);
        if out.timed_out {
            CommandResult::TimedOut
        } else if out.code == Some(0) {
            CommandResult::Succeeded(out.stdout)
        } else {
            CommandResult::Failed
        }
    }

    fn run_output(
        &self,
        command: &str,
        args: &[String],
        timeout: std::time::Duration,
    ) -> CommandOutput {
        let spawned = std::process::Command::new(command)
            .args(args)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn();
        let child = match spawned {
            Ok(child) => child,
            Err(_) => return CommandOutput::default(),
        };
        let pid = child.id();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(child.wait_with_output());
        });
        match rx.recv_timeout(timeout) {
            Ok(Ok(out)) => CommandOutput {
                stdout: out.stdout,
                code: out.status.code(),
                timed_out: false,
            },
            Ok(Err(_)) => CommandOutput::default(),
            Err(_) => {
                kill_pid(pid);
                CommandOutput {
                    stdout: Vec::new(),
                    code: None,
                    timed_out: true,
                }
            }
        }
    }
}

/// Best-effort kill of a probe process that overran its timeout.
#[cfg(unix)]
fn kill_pid(pid: u32) {
    let _ = std::process::Command::new("kill")
        .args(["-9", &pid.to_string()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

#[cfg(not(unix))]
fn kill_pid(_pid: u32) {}

/// Map a command result onto a probe result. A command probe counts as
/// available only when it exits 0 *and* produced output; an empty listing
/// (e.g. `smartctl --scan` with no devices) means the capability cannot do
/// its job yet.
pub fn command_probe_result(result: CommandResult) -> ProbeResult {
    match result {
        CommandResult::Succeeded(stdout) => ProbeResult {
            available: !stdout.is_empty(),
            detail: Some(String::from_utf8_lossy(&stdout).trim().to_string()),
        },
        CommandResult::Failed | CommandResult::TimedOut => ProbeResult {
            available: false,
            detail: None,
        },
    }
}

/// Filesystem types recognized by `storage.fs.detect` output. LVM shows up
/// as `LVM2_member` in `lsblk -f` FSTYPE columns.
pub const KNOWN_FS_TYPES: [&str; 6] = ["ext4", "ntfs3", "btrfs", "zfs", "xfs", "LVM2_member"];

/// Extract recognized filesystem types from `storage.fs.detect` probe detail
/// (typically `lsblk -f` output). Preserves order of first appearance.
pub fn detect_fs_types(detail: &str) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    for token in detail.split_whitespace() {
        if KNOWN_FS_TYPES.contains(&token) && !seen.iter().any(|t| t == token) {
            seen.push(token.to_string());
        }
    }
    seen
}

/// Host probe evaluator. Non-Linux targets always report unavailable.
#[derive(Debug, Default)]
pub struct HostProbe;

#[cfg(target_os = "linux")]
impl ProbeEvaluator for HostProbe {
    fn evaluate(&self, probe: &ProbeKind) -> ProbeResult {
        match probe {
            ProbeKind::UnixSocket { path } | ProbeKind::Path { path } => ProbeResult {
                available: std::path::Path::new(path).exists(),
                detail: None,
            },
            ProbeKind::Command { command, args } => {
                command_probe_result(SystemRunner.run(command, args, COMMAND_PROBE_TIMEOUT))
            }
        }
    }
}

#[cfg(not(target_os = "linux"))]
impl ProbeEvaluator for HostProbe {
    fn evaluate(&self, _probe: &ProbeKind) -> ProbeResult {
        ProbeResult {
            available: false,
            detail: None,
        }
    }
}

/// Built-in capability registry loaded from static data.
#[derive(Debug, Clone)]
pub struct CapabilityRegistry {
    entries: HashMap<String, Capability>,
}

impl CapabilityRegistry {
    /// Construct the built-in registry. Returns an error if static data is
    /// malformed, which would be a programming error.
    pub fn builtin() -> Result<Self, String> {
        let parsed: RegistryData = toml::from_str(BUILTIN_TOML)
            .map_err(|e| format!("invalid built-in capability registry: {e}"))?;
        let mut entries = HashMap::new();
        for cap in parsed.capabilities {
            if !is_capability_name(&cap.name) {
                return Err(format!("invalid capability name: {}", cap.name));
            }
            if entries.insert(cap.name.clone(), cap).is_some() {
                return Err("duplicate capability in registry".into());
            }
        }
        Ok(Self { entries })
    }

    pub fn get(&self, name: &str) -> Option<&Capability> {
        self.entries.get(name)
    }

    pub fn all(&self) -> impl Iterator<Item = &Capability> {
        self.entries.values()
    }

    /// Evaluate one capability. Unknown capabilities report unavailable with
    /// no package hints (per `docs/modules.md`, patches are welcome).
    pub fn probe(
        &self,
        name: &str,
        distro: &str,
        evaluator: &(impl ProbeEvaluator + ?Sized),
    ) -> ProbeOutcome {
        match self.get(name) {
            Some(cap) => {
                let result = evaluator.evaluate(&cap.probe);
                ProbeOutcome {
                    name: name.to_string(),
                    available: result.available,
                    detail: result.detail,
                    suggested_packages: cap.packages.for_distro(distro).to_vec(),
                }
            }
            None => ProbeOutcome {
                name: name.to_string(),
                available: false,
                detail: None,
                suggested_packages: Vec::new(),
            },
        }
    }

    /// Evaluate all `requires` of a module; returns missing capability names.
    pub fn missing(
        &self,
        required: &[String],
        distro: &str,
        evaluator: &(impl ProbeEvaluator + ?Sized),
    ) -> Vec<ProbeOutcome> {
        required
            .iter()
            .map(|name| self.probe(name, distro, evaluator))
            .filter(|outcome| !outcome.available)
            .collect()
    }
}

#[derive(Debug, Deserialize)]
struct RegistryData {
    capabilities: Vec<Capability>,
}

/// Static registry data. Package mappings are data, never executed by Nastra.
pub const BUILTIN_TOML: &str = r#"
[[capabilities]]
name = "container.docker-api"
description = "Docker Engine API socket"
[capabilities.probe]
type = "unix-socket"
path = "/run/docker.sock"
[capabilities.packages]
debian = ["docker.io"]
fedora = ["docker-ce", "docker-ce-cli", "containerd.io"]
arch = ["docker"]
opensuse = ["docker"]

[[capabilities]]
name = "storage.btrfs"
description = "Btrfs filesystem utilities"
[capabilities.probe]
type = "command"
command = "btrfs"
args = ["--version"]
[capabilities.packages]
debian = ["btrfs-progs"]
fedora = ["btrfs-progs"]
arch = ["btrfs-progs"]
opensuse = ["btrfsprogs"]

[[capabilities]]
name = "storage.zfs"
description = "ZFS management utilities"
[capabilities.probe]
type = "command"
command = "zpool"
args = ["version"]
[capabilities.packages]
debian = ["zfsutils-linux"]
fedora = ["zfs"]
arch = ["zfs-utils"]
opensuse = ["zfs"]

[[capabilities]]
name = "virtualization.libvirt"
description = "libvirt daemon socket"
[capabilities.probe]
type = "unix-socket"
path = "/run/libvirt/libvirt-sock"
[capabilities.packages]
debian = ["libvirt-daemon-system"]
fedora = ["libvirt-daemon"]
arch = ["libvirt"]
opensuse = ["libvirt"]

[[capabilities]]
name = "logging.journald"
description = "systemd journal files"
[capabilities.probe]
type = "path"
path = "/run/systemd/journal/socket"
[capabilities.packages]
debian = ["systemd"]
fedora = ["systemd"]
arch = ["systemd"]
opensuse = ["systemd"]

[[capabilities]]
name = "service.systemd"
description = "systemd D-Bus socket"
[capabilities.probe]
type = "path"
path = "/run/systemd/private"
[capabilities.packages]
debian = ["systemd"]
fedora = ["systemd"]
arch = ["systemd"]
opensuse = ["systemd"]

[[capabilities]]
name = "storage.smart"
description = "SMART disk monitoring (device scan via smartmontools)"
[capabilities.probe]
type = "command"
command = "smartctl"
args = ["--scan"]
[capabilities.packages]
debian = ["smartmontools"]
fedora = ["smartmontools"]
arch = ["smartmontools"]
opensuse = ["smartmontools"]

[[capabilities]]
name = "storage.mdraid"
description = "Linux md RAID arrays (mdadm detail scan)"
[capabilities.probe]
type = "command"
command = "mdadm"
args = ["--detail", "--scan"]
[capabilities.packages]
debian = ["mdadm"]
fedora = ["mdadm"]
arch = ["mdadm"]
opensuse = ["mdadm"]

[[capabilities]]
name = "storage.fs.detect"
description = "Block device filesystem type detection (lsblk/blkid)"
[capabilities.probe]
type = "command"
command = "lsblk"
args = ["-f"]
[capabilities.packages]
debian = ["util-linux"]
fedora = ["util-linux"]
arch = ["util-linux"]
opensuse = ["util-linux"]

[[capabilities]]
name = "storage.mount"
description = "Mount and unmount filesystems (util-linux mount/umount)"
[capabilities.probe]
type = "command"
command = "mount"
args = ["--version"]
[capabilities.packages]
debian = ["util-linux"]
fedora = ["util-linux"]
arch = ["util-linux"]
opensuse = ["util-linux"]

[[capabilities]]
name = "storage.rsync"
description = "rsync file copy tool"
[capabilities.probe]
type = "command"
command = "rsync"
args = ["--version"]
[capabilities.packages]
debian = ["rsync"]
fedora = ["rsync"]
arch = ["rsync"]
opensuse = ["rsync"]

[[capabilities]]
name = "sharing.samba"
description = "Samba server"
[capabilities.probe]
type = "command"
command = "smbd"
args = ["--version"]
[capabilities.packages]
debian = ["samba"]
fedora = ["samba"]
arch = ["samba"]
opensuse = ["samba"]

[[capabilities]]
name = "sharing.nfs"
description = "Kernel NFS server tools"
[capabilities.probe]
type = "command"
command = "rpc.mountd"
args = ["--version"]
[capabilities.packages]
debian = ["nfs-kernel-server"]
fedora = ["nfs-utils"]
arch = ["nfs-utils"]
opensuse = ["nfs-utils"]

[[capabilities]]
name = "backup.restic"
description = "restic backup tool"
[capabilities.probe]
type = "command"
command = "restic"
args = ["version"]
[capabilities.packages]
debian = ["restic"]
fedora = ["restic"]
arch = ["restic"]
opensuse = ["restic"]
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct FakeProbe {
        hits: RefCell<Vec<String>>,
        available: bool,
    }

    impl FakeProbe {
        fn new(available: bool) -> Self {
            Self {
                hits: RefCell::new(Vec::new()),
                available,
            }
        }
    }

    impl ProbeEvaluator for FakeProbe {
        fn evaluate(&self, probe: &ProbeKind) -> ProbeResult {
            let key = match probe {
                ProbeKind::UnixSocket { path } | ProbeKind::Path { path } => path.clone(),
                ProbeKind::Command { command, .. } => command.clone(),
            };
            self.hits.borrow_mut().push(key);
            ProbeResult {
                available: self.available,
                detail: None,
            }
        }
    }

    /// Mock command runner: canned results keyed by command name.
    struct MockRunner {
        results: Vec<(&'static str, CommandResult)>,
        calls: RefCell<Vec<String>>,
    }

    impl MockRunner {
        fn new(results: &[(&'static str, CommandResult)]) -> Self {
            Self {
                results: results.to_vec(),
                calls: RefCell::new(Vec::new()),
            }
        }
    }

    impl CommandRunner for MockRunner {
        fn run(
            &self,
            command: &str,
            _args: &[String],
            _timeout: std::time::Duration,
        ) -> CommandResult {
            self.calls.borrow_mut().push(command.to_string());
            self.results
                .iter()
                .find(|(name, _)| *name == command)
                .map(|(_, result)| result.clone())
                .unwrap_or(CommandResult::Failed)
        }
    }

    /// Evaluator that routes command probes through an injected runner.
    struct RunnerProbe<'a> {
        runner: &'a dyn CommandRunner,
    }

    impl ProbeEvaluator for RunnerProbe<'_> {
        fn evaluate(&self, probe: &ProbeKind) -> ProbeResult {
            match probe {
                ProbeKind::Command { command, args } => {
                    command_probe_result(self.runner.run(command, args, COMMAND_PROBE_TIMEOUT))
                }
                ProbeKind::UnixSocket { .. } | ProbeKind::Path { .. } => ProbeResult {
                    available: false,
                    detail: None,
                },
            }
        }
    }

    #[test]
    fn system_runner_reports_success_with_stdout() {
        match SystemRunner.run("echo", &["hi".to_string()], COMMAND_PROBE_TIMEOUT) {
            CommandResult::Succeeded(stdout) => {
                assert_eq!(String::from_utf8_lossy(&stdout).trim(), "hi");
            }
            other => panic!("expected success, got {other:?}"),
        }
    }

    #[test]
    fn system_runner_reports_failure_on_nonzero_exit() {
        assert_eq!(
            SystemRunner.run("false", &[], COMMAND_PROBE_TIMEOUT),
            CommandResult::Failed
        );
        assert_eq!(
            SystemRunner.run("nastra-no-such-command", &[], COMMAND_PROBE_TIMEOUT),
            CommandResult::Failed
        );
    }

    #[test]
    fn system_runner_reports_timeout_and_kills_the_command() {
        let result = SystemRunner.run(
            "sleep",
            &["2".to_string()],
            std::time::Duration::from_millis(50),
        );
        assert_eq!(result, CommandResult::TimedOut);
    }

    #[test]
    fn builtin_registry_contains_documented_capabilities() {
        let reg = CapabilityRegistry::builtin().unwrap();
        for name in [
            "container.docker-api",
            "storage.btrfs",
            "virtualization.libvirt",
            "logging.journald",
            "service.systemd",
        ] {
            assert!(reg.get(name).is_some(), "missing {name}");
        }
        assert_eq!(
            reg.get("container.docker-api").unwrap().probe,
            ProbeKind::UnixSocket {
                path: "/run/docker.sock".into()
            }
        );
        assert_eq!(
            reg.get("container.docker-api")
                .unwrap()
                .packages
                .for_distro("debian"),
            &["docker.io".to_string()]
        );
        assert_eq!(
            reg.get("container.docker-api")
                .unwrap()
                .packages
                .for_distro("fedora"),
            &[
                "docker-ce".to_string(),
                "docker-ce-cli".to_string(),
                "containerd.io".to_string()
            ]
        );
    }

    #[test]
    fn rsync_capability_uses_command_probe_and_package_mappings() {
        let reg = CapabilityRegistry::builtin().unwrap();
        let cap = reg.get("storage.rsync").expect("storage.rsync missing");
        assert_eq!(
            cap.probe,
            ProbeKind::Command {
                command: "rsync".into(),
                args: vec!["--version".into()],
            }
        );
        assert_eq!(cap.packages.for_distro("debian"), &["rsync".to_string()]);
        assert_eq!(cap.packages.for_distro("fedora"), &["rsync".to_string()]);

        let probe = FakeProbe::new(false);
        let missing = reg.missing(&["storage.rsync".into()], "debian", &probe);
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].suggested_packages, vec!["rsync".to_string()]);
        assert_eq!(*probe.hits.borrow(), vec!["rsync".to_string()]);
    }

    #[test]
    fn smart_capability_uses_smartctl_scan_probe() {
        let reg = CapabilityRegistry::builtin().unwrap();
        let cap = reg.get("storage.smart").expect("storage.smart missing");
        assert_eq!(
            cap.probe,
            ProbeKind::Command {
                command: "smartctl".into(),
                args: vec!["--scan".into()],
            }
        );
        for distro in ["debian", "ubuntu", "fedora", "arch", "opensuse"] {
            assert_eq!(
                cap.packages.for_distro(distro),
                &["smartmontools".to_string()],
                "unexpected package hint for {distro}"
            );
        }
    }

    #[test]
    fn smart_probe_available_when_scan_lists_devices() {
        let reg = CapabilityRegistry::builtin().unwrap();
        let runner = MockRunner::new(&[(
            "smartctl",
            CommandResult::Succeeded(b"/dev/sda -d sat\n/dev/nvme0 -d nvme\n".to_vec()),
        )]);
        let out = reg.probe("storage.smart", "debian", &RunnerProbe { runner: &runner });
        assert!(out.available);
        assert_eq!(
            out.detail.as_deref(),
            Some("/dev/sda -d sat\n/dev/nvme0 -d nvme")
        );
        assert_eq!(*runner.calls.borrow(), vec!["smartctl".to_string()]);
    }

    #[test]
    fn smart_probe_unavailable_on_failure_or_timeout() {
        let reg = CapabilityRegistry::builtin().unwrap();
        for result in [CommandResult::Failed, CommandResult::TimedOut] {
            let runner = MockRunner::new(&[("smartctl", result.clone())]);
            let out = reg.probe("storage.smart", "debian", &RunnerProbe { runner: &runner });
            assert!(!out.available, "{result:?} should be unavailable");
            assert_eq!(out.detail, None);
            assert_eq!(out.suggested_packages, vec!["smartmontools".to_string()]);
        }
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn smart_probe_unavailable_on_non_linux() {
        let reg = CapabilityRegistry::builtin().unwrap();
        let out = reg.probe("storage.smart", "debian", &HostProbe);
        assert!(!out.available);
        assert_eq!(out.detail, None);
        assert_eq!(out.suggested_packages, vec!["smartmontools".to_string()]);
    }

    #[test]
    fn mdraid_capability_uses_mdadm_detail_scan_probe() {
        let reg = CapabilityRegistry::builtin().unwrap();
        let cap = reg.get("storage.mdraid").expect("storage.mdraid missing");
        assert_eq!(
            cap.probe,
            ProbeKind::Command {
                command: "mdadm".into(),
                args: vec!["--detail".into(), "--scan".into()],
            }
        );
        for distro in ["debian", "ubuntu", "fedora", "arch", "opensuse"] {
            assert_eq!(
                cap.packages.for_distro(distro),
                &["mdadm".to_string()],
                "unexpected package hint for {distro}"
            );
        }
    }

    #[test]
    fn mdraid_probe_available_when_arrays_are_listed() {
        let reg = CapabilityRegistry::builtin().unwrap();
        let runner = MockRunner::new(&[(
            "mdadm",
            CommandResult::Succeeded(b"ARRAY /dev/md0 metadata=1.2 num-devices=2\n".to_vec()),
        )]);
        let out = reg.probe("storage.mdraid", "debian", &RunnerProbe { runner: &runner });
        assert!(out.available);
        assert_eq!(
            out.detail.as_deref(),
            Some("ARRAY /dev/md0 metadata=1.2 num-devices=2")
        );
    }

    #[test]
    fn mdraid_probe_unavailable_on_failure_or_timeout() {
        let reg = CapabilityRegistry::builtin().unwrap();
        for result in [CommandResult::Failed, CommandResult::TimedOut] {
            let runner = MockRunner::new(&[("mdadm", result.clone())]);
            let out = reg.probe("storage.mdraid", "arch", &RunnerProbe { runner: &runner });
            assert!(!out.available, "{result:?} should be unavailable");
            assert_eq!(out.detail, None);
            assert_eq!(out.suggested_packages, vec!["mdadm".to_string()]);
        }
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn mdraid_probe_unavailable_on_non_linux() {
        let reg = CapabilityRegistry::builtin().unwrap();
        let out = reg.probe("storage.mdraid", "debian", &HostProbe);
        assert!(!out.available);
        assert_eq!(out.detail, None);
    }

    #[test]
    fn fs_detect_capability_uses_lsblk_probe_with_util_linux_hint() {
        let reg = CapabilityRegistry::builtin().unwrap();
        let cap = reg
            .get("storage.fs.detect")
            .expect("storage.fs.detect missing");
        assert_eq!(
            cap.probe,
            ProbeKind::Command {
                command: "lsblk".into(),
                args: vec!["-f".into()],
            }
        );
        for distro in ["debian", "ubuntu", "fedora", "arch", "opensuse"] {
            assert_eq!(
                cap.packages.for_distro(distro),
                &["util-linux".to_string()],
                "unexpected package hint for {distro}"
            );
        }
    }

    #[test]
    fn fs_detect_probe_available_and_parses_filesystem_types() {
        let reg = CapabilityRegistry::builtin().unwrap();
        let runner = MockRunner::new(&[(
            "lsblk",
            CommandResult::Succeeded(
                b"NAME FSTYPE\nsda\n|-sda1 ext4\n`-sda2 swap\nsdb  btrfs\nsdc  xfs\n".to_vec(),
            ),
        )]);
        let out = reg.probe(
            "storage.fs.detect",
            "debian",
            &RunnerProbe { runner: &runner },
        );
        assert!(out.available);
        let detail = out.detail.expect("detail should carry lsblk output");
        assert_eq!(detect_fs_types(&detail), vec!["ext4", "btrfs", "xfs"]);
    }

    #[test]
    fn fs_detect_types_recognize_common_filesystems() {
        assert_eq!(
            detect_fs_types("ext4 ntfs3 btrfs zfs xfs LVM2_member crypto_luks"),
            vec!["ext4", "ntfs3", "btrfs", "zfs", "xfs", "LVM2_member"]
        );
        assert!(detect_fs_types("swap vfat").is_empty());
    }

    #[test]
    fn fs_detect_probe_unavailable_on_failure_or_timeout() {
        let reg = CapabilityRegistry::builtin().unwrap();
        for result in [CommandResult::Failed, CommandResult::TimedOut] {
            let runner = MockRunner::new(&[("lsblk", result.clone())]);
            let out = reg.probe(
                "storage.fs.detect",
                "fedora",
                &RunnerProbe { runner: &runner },
            );
            assert!(!out.available, "{result:?} should be unavailable");
            assert_eq!(out.detail, None);
            assert_eq!(out.suggested_packages, vec!["util-linux".to_string()]);
        }
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn fs_detect_probe_unavailable_on_non_linux() {
        let reg = CapabilityRegistry::builtin().unwrap();
        let out = reg.probe("storage.fs.detect", "debian", &HostProbe);
        assert!(!out.available);
        assert_eq!(out.detail, None);
    }

    #[test]
    fn mount_capability_uses_mount_version_probe_with_util_linux_hint() {
        let reg = CapabilityRegistry::builtin().unwrap();
        let cap = reg.get("storage.mount").expect("storage.mount missing");
        assert_eq!(
            cap.probe,
            ProbeKind::Command {
                command: "mount".into(),
                args: vec!["--version".into()],
            }
        );
        assert_eq!(
            cap.description,
            "Mount and unmount filesystems (util-linux mount/umount)"
        );
        for distro in ["debian", "ubuntu", "fedora", "arch", "opensuse"] {
            assert_eq!(
                cap.packages.for_distro(distro),
                &["util-linux".to_string()],
                "unexpected package hint for {distro}"
            );
        }
    }

    #[test]
    fn mount_probe_available_when_mount_prints_a_version() {
        let reg = CapabilityRegistry::builtin().unwrap();
        let runner = MockRunner::new(&[(
            "mount",
            CommandResult::Succeeded(b"mount from util-linux 2.40.2\n".to_vec()),
        )]);
        let out = reg.probe("storage.mount", "debian", &RunnerProbe { runner: &runner });
        assert!(out.available);
        assert_eq!(out.detail.as_deref(), Some("mount from util-linux 2.40.2"));
        assert_eq!(*runner.calls.borrow(), vec!["mount".to_string()]);
    }

    #[test]
    fn mount_probe_unavailable_on_failure_or_timeout() {
        let reg = CapabilityRegistry::builtin().unwrap();
        for result in [CommandResult::Failed, CommandResult::TimedOut] {
            let runner = MockRunner::new(&[("mount", result.clone())]);
            let out = reg.probe("storage.mount", "debian", &RunnerProbe { runner: &runner });
            assert!(!out.available, "{result:?} should be unavailable");
            assert_eq!(out.detail, None);
            assert_eq!(out.suggested_packages, vec!["util-linux".to_string()]);
        }
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn mount_probe_unavailable_on_non_linux() {
        let reg = CapabilityRegistry::builtin().unwrap();
        let out = reg.probe("storage.mount", "debian", &HostProbe);
        assert!(!out.available);
        assert_eq!(out.detail, None);
        assert_eq!(out.suggested_packages, vec!["util-linux".to_string()]);
    }

    #[test]
    fn probe_trait_allows_fake_implementation() {
        let reg = CapabilityRegistry::builtin().unwrap();
        let probe = FakeProbe::new(true);
        let out = reg.probe("container.docker-api", "debian", &probe);
        assert!(out.available);
        assert_eq!(*probe.hits.borrow(), vec!["/run/docker.sock".to_string()]);
    }

    #[test]
    fn missing_reports_unknown_capability_without_packages() {
        let reg = CapabilityRegistry::builtin().unwrap();
        let probe = FakeProbe::new(false);
        let missing = reg.missing(
            &["container.docker-api".into(), "storage.unknown".into()],
            "fedora",
            &probe,
        );
        assert_eq!(missing.len(), 2);
        assert_eq!(missing[0].suggested_packages.len(), 3);
        assert!(missing[1].suggested_packages.is_empty());
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn non_linux_host_probes_are_unavailable() {
        let reg = CapabilityRegistry::builtin().unwrap();
        let out = reg.probe("storage.btrfs", "debian", &HostProbe);
        assert!(!out.available);
        let out = reg.probe("storage.rsync", "debian", &HostProbe);
        assert!(!out.available);
        assert_eq!(out.suggested_packages, vec!["rsync".to_string()]);
    }
}
