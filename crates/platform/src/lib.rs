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

/// Outcome of evaluating a capability probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeOutcome {
    pub name: String,
    pub available: bool,
    /// Package names suggested when unavailable, resolved for the host distro.
    pub suggested_packages: Vec<String>,
}

/// Evaluate a single probe against the host.
pub trait ProbeEvaluator {
    fn evaluate(&self, probe: &ProbeKind) -> bool;
}

/// Host probe evaluator. Non-Linux targets always report unavailable.
#[derive(Debug, Default)]
pub struct HostProbe;

#[cfg(target_os = "linux")]
impl ProbeEvaluator for HostProbe {
    fn evaluate(&self, probe: &ProbeKind) -> bool {
        match probe {
            ProbeKind::UnixSocket { path } | ProbeKind::Path { path } => {
                std::path::Path::new(path).exists()
            }
            ProbeKind::Command { command, args } => std::process::Command::new(command)
                .args(args)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false),
        }
    }
}

#[cfg(not(target_os = "linux"))]
impl ProbeEvaluator for HostProbe {
    fn evaluate(&self, _probe: &ProbeKind) -> bool {
        false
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
    pub fn probe(&self, name: &str, distro: &str, evaluator: &impl ProbeEvaluator) -> ProbeOutcome {
        match self.get(name) {
            Some(cap) => ProbeOutcome {
                name: name.to_string(),
                available: evaluator.evaluate(&cap.probe),
                suggested_packages: cap.packages.for_distro(distro).to_vec(),
            },
            None => ProbeOutcome {
                name: name.to_string(),
                available: false,
                suggested_packages: Vec::new(),
            },
        }
    }

    /// Evaluate all `requires` of a module; returns missing capability names.
    pub fn missing(
        &self,
        required: &[String],
        distro: &str,
        evaluator: &impl ProbeEvaluator,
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
description = "SMART disk monitoring tool"
[capabilities.probe]
type = "command"
command = "smartctl"
args = ["--version"]
[capabilities.packages]
debian = ["smartmontools"]
fedora = ["smartmontools"]
arch = ["smartmontools"]
opensuse = ["smartmontools"]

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
command = "exportfs"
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
        fn evaluate(&self, probe: &ProbeKind) -> bool {
            let key = match probe {
                ProbeKind::UnixSocket { path } | ProbeKind::Path { path } => path.clone(),
                ProbeKind::Command { command, .. } => command.clone(),
            };
            self.hits.borrow_mut().push(key);
            self.available
        }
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
