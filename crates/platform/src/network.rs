//! Network interface probing (`docs/api.md` "设置页端点",
//! `GET /api/v1/network/interfaces`).
//!
//! Per `docs/dependencies.md` Nastra shells out to the distribution tools with
//! machine-readable output. Here that tool is `ip` (iproute2, present on every
//! Linux NAS): `ip -d -j addr show` prints one JSON object per interface with
//! `addr_info[]` carrying `family` (`inet` = IPv4, `inet6` = IPv6), `local`
//! and `prefixlen`; `-d` adds `linkinfo`, which is the only place the VLAN id
//! of a subinterface appears. This is the standard iproute2 JSON surface;
//! every parser below is a pure function over that stdout so it stays
//! unit-testable without the tool installed.
//!
//! Addresses are classified by `family`, never by string shape: an address is
//! IPv4 exactly when iproute2 reports `family: inet` and IPv6 when it reports
//! `family: inet6`; other families (mpls, brid, …) are ignored.

use crate::capability::{CommandResult, CommandRunner};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Upper bound for one `ip` probe (it returns quickly, the bound only guards
/// against a hung process).
pub const NETWORK_COMMAND_TIMEOUT: Duration = Duration::from_secs(10);

/// The all-zero MAC (loopback and some tunnels): never useful to display.
const ZERO_MAC: &str = "00:00:00:00:00:00";

/// One network interface (`docs/api.md`, `GET /api/v1/network/interfaces`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkInterface {
    /// Interface name as the kernel reports it (`eth0`, `eth0.10`, `lo`).
    pub name: String,
    /// Kernel operstate, lowercased (`up` / `down` / `unknown`).
    pub state: String,
    /// MAC address, present for real links (loopback all-zeros is filtered).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mac: Option<String>,
    /// All addresses (`addr/prefixlen`), IPv4 first then IPv6 (docs/api.md).
    pub addresses: Vec<String>,
    /// IPv4 addresses (`family: inet`), a subset of [`Self::addresses`].
    #[serde(default)]
    pub ipv4: Vec<String>,
    /// IPv6 addresses (`family: inet6`), a subset of [`Self::addresses`].
    #[serde(default)]
    pub ipv6: Vec<String>,
    /// VLANs on this interface: for a VLAN subinterface its own id, for a
    /// trunk the ids/names of its VLAN children.
    #[serde(default)]
    pub vlans: Vec<VlanInfo>,
}

/// One VLAN attachment (`docs/api.md`, `vlans: [{ id, name }]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VlanInfo {
    /// 802.1Q VLAN id from `linkinfo.info_data.id`.
    pub id: u16,
    /// Name of the VLAN interface carrying the id.
    pub name: String,
}

// --- iproute2 JSON ----------------------------------------------------------

#[derive(Debug, Deserialize)]
struct IpRow {
    #[serde(default)]
    ifindex: Option<u32>,
    #[serde(default, rename = "ifname")]
    name: Option<String>,
    #[serde(default)]
    operstate: Option<String>,
    #[serde(default)]
    address: Option<String>,
    /// ifindex of the parent link (VLAN subinterfaces point at the trunk).
    #[serde(default)]
    link: Option<u32>,
    #[serde(default, rename = "addr_info")]
    addr_info: Vec<AddrRow>,
    #[serde(default)]
    linkinfo: Option<LinkInfo>,
}

#[derive(Debug, Deserialize)]
struct AddrRow {
    #[serde(default)]
    family: Option<String>,
    #[serde(default)]
    local: Option<String>,
    #[serde(default)]
    prefixlen: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct LinkInfo {
    #[serde(default, rename = "info_kind")]
    info_kind: Option<String>,
    #[serde(default, rename = "info_data")]
    info_data: Option<VlanData>,
}

#[derive(Debug, Deserialize)]
struct VlanData {
    #[serde(default)]
    id: Option<u16>,
}

/// Format one `addr_info` entry as `local/prefixlen`; `None` for entries the
/// kernel reported without a local address.
fn format_address(row: &AddrRow) -> Option<String> {
    let local = row.local.as_deref()?.trim();
    if local.is_empty() {
        return None;
    }
    Some(match row.prefixlen {
        Some(prefixlen) => format!("{local}/{prefixlen}"),
        None => local.to_string(),
    })
}

/// Parse `ip -j -d addr show` stdout into the interface list. `Err` carries a
/// short reason when the output is unusable; rows without a name are skipped
/// rather than failing the whole listing.
pub fn parse_interfaces(text: &str) -> Result<Vec<NetworkInterface>, String> {
    let rows: Vec<IpRow> =
        serde_json::from_str(text).map_err(|e| format!("invalid ip json: {e}"))?;

    // First pass: build one entry per row and remember ifindex → name so the
    // second pass can attach VLAN children to their trunk.
    let mut interfaces: Vec<NetworkInterface> = Vec::new();
    let mut names: Vec<(u32, String)> = Vec::new();
    for row in &rows {
        let Some(name) = row.name.as_deref().map(str::trim).filter(|n| !n.is_empty()) else {
            continue;
        };
        let mut ipv4: Vec<String> = Vec::new();
        let mut ipv6: Vec<String> = Vec::new();
        for addr in &row.addr_info {
            let Some(formatted) = format_address(addr) else {
                continue;
            };
            match addr.family.as_deref() {
                // IPv4 and IPv6 only, classified by the kernel's family field.
                Some("inet") => ipv4.push(formatted),
                Some("inet6") => ipv6.push(formatted),
                _ => {}
            }
        }
        let mac = row
            .address
            .as_deref()
            .map(str::trim)
            .filter(|mac| !mac.is_empty() && *mac != ZERO_MAC)
            .map(str::to_string);
        let mut vlans = Vec::new();
        // A VLAN subinterface carries its own id in linkinfo (only with -d).
        if let Some(linkinfo) = &row.linkinfo
            && linkinfo.info_kind.as_deref() == Some("vlan")
            && let Some(id) = linkinfo.info_data.as_ref().and_then(|data| data.id)
        {
            vlans.push(VlanInfo {
                id,
                name: name.to_string(),
            });
        }
        if let Some(ifindex) = row.ifindex {
            names.push((ifindex, name.to_string()));
        }
        interfaces.push(NetworkInterface {
            name: name.to_string(),
            state: row
                .operstate
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_else(|| "unknown".to_string()),
            mac,
            addresses: [ipv4.clone(), ipv6.clone()].concat(),
            ipv4,
            ipv6,
            vlans,
        });
    }

    // Second pass: a VLAN subinterface also appears in its parent's list so
    // the trunk row can show what it carries.
    let children: Vec<(u32, VlanInfo)> = rows
        .iter()
        .filter_map(|row| {
            let vlan = interfaces
                .iter()
                .find(|entry| Some(&entry.name) == row.name.as_ref())
                .and_then(|entry| entry.vlans.first().cloned())?;
            row.link.map(|parent| (parent, vlan))
        })
        .collect();
    for (parent_index, vlan) in children {
        let Some((_, parent_name)) = names.iter().find(|(ifindex, _)| *ifindex == parent_index)
        else {
            continue;
        };
        if let Some(parent) = interfaces
            .iter_mut()
            .find(|entry| &entry.name == parent_name)
            && !parent.vlans.contains(&vlan)
        {
            parent.vlans.push(vlan);
        }
    }
    Ok(interfaces)
}

// --- runtime helper ---------------------------------------------------------

fn run(runner: &dyn CommandRunner, args: &[&str]) -> Option<String> {
    let owned: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    match runner.run(args[0], &owned[1..], NETWORK_COMMAND_TIMEOUT) {
        CommandResult::Succeeded(stdout) => Some(String::from_utf8_lossy(&stdout).into_owned()),
        _ => None,
    }
}

/// List interfaces via `ip -j -d addr show`. `Err` carries a short reason when
/// the tool is missing or its output is unusable.
pub fn list_interfaces(runner: &dyn CommandRunner) -> Result<Vec<NetworkInterface>, String> {
    let out = run(runner, &["ip", "-j", "-d", "addr", "show"])
        .ok_or_else(|| "ip is not available".to_string())?;
    parse_interfaces(&out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capability::CommandRunner;
    use std::cell::RefCell;

    struct MockRunner {
        answers: Vec<(&'static str, &'static str)>,
        calls: RefCell<Vec<String>>,
    }

    impl MockRunner {
        fn new(answers: &[(&'static str, &'static str)]) -> Self {
            Self {
                answers: answers.to_vec(),
                calls: RefCell::new(Vec::new()),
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
            for (prefix, output) in &self.answers {
                if joined.starts_with(prefix) {
                    return CommandResult::Succeeded(output.as_bytes().to_vec());
                }
            }
            CommandResult::Failed
        }
    }

    /// Realistic `ip -j -d addr show` output: loopback with v4+v6, a trunk
    /// with global v4 and link-local v6, and its VLAN subinterface.
    const IP_JSON: &str = r#"[
        {
            "ifindex": 1,
            "ifname": "lo",
            "flags": ["LOOPBACK","UP","LOWER_UP"],
            "mtu": 65536,
            "operstate": "UNKNOWN",
            "link_type": "loopback",
            "address": "00:00:00:00:00:00",
            "addr_info": [
                {"family": "inet", "local": "127.0.0.1", "prefixlen": 8,
                 "scope": "host", "label": "lo",
                 "valid_life_time": 4294967295, "preferred_life_time": 4294967295},
                {"family": "inet6", "local": "::1", "prefixlen": 128,
                 "scope": "host",
                 "valid_life_time": 4294967295, "preferred_life_time": 4294967295}
            ]
        },
        {
            "ifindex": 2,
            "ifname": "eth0",
            "flags": ["BROADCAST","MULTICAST","UP","LOWER_UP"],
            "mtu": 1500,
            "operstate": "UP",
            "link_type": "ether",
            "address": "aa:bb:cc:dd:ee:ff",
            "addr_info": [
                {"family": "inet", "local": "192.168.1.10", "prefixlen": 24,
                 "scope": "global", "label": "eth0",
                 "valid_life_time": 4294967295, "preferred_life_time": 4294967295},
                {"family": "inet6", "local": "fe80::aabb:ccff:fedd:eeff",
                 "prefixlen": 64, "scope": "link",
                 "valid_life_time": 4294967295, "preferred_life_time": 4294967295},
                {"family": "inet6", "local": "fd00::10", "prefixlen": 64,
                 "scope": "global",
                 "valid_life_time": 4294967295, "preferred_life_time": 4294967295}
            ]
        },
        {
            "ifindex": 5,
            "ifname": "eth0.10",
            "flags": ["BROADCAST","MULTICAST","UP","LOWER_UP"],
            "mtu": 1500,
            "operstate": "UP",
            "link_type": "ether",
            "address": "aa:bb:cc:dd:ee:ff",
            "link": 2,
            "linkinfo": {
                "info_kind": "vlan",
                "info_slave_data": [],
                "info_data": {
                    "protocol": "802.1Q", "id": 10, "flag": ["REORDER_HDR"],
                    "num_vlans": 0
                }
            },
            "addr_info": [
                {"family": "inet", "local": "10.0.10.1", "prefixlen": 24,
                 "scope": "global",
                 "valid_life_time": 4294967295, "preferred_life_time": 4294967295}
            ]
        }
    ]"#;

    #[test]
    fn parses_v4_v6_mac_and_vlans() {
        let interfaces = parse_interfaces(IP_JSON).unwrap();
        assert_eq!(
            interfaces
                .iter()
                .map(|i| i.name.as_str())
                .collect::<Vec<_>>(),
            vec!["lo", "eth0", "eth0.10"]
        );

        // Loopback: both families, no mac (all-zero filtered).
        let lo = &interfaces[0];
        assert_eq!(lo.state, "unknown");
        assert_eq!(lo.mac, None);
        assert_eq!(lo.ipv4, vec!["127.0.0.1/8"]);
        assert_eq!(lo.ipv6, vec!["::1/128"]);
        assert_eq!(lo.addresses, vec!["127.0.0.1/8", "::1/128"]);
        assert!(lo.vlans.is_empty());

        // eth0: classified v4 and v6 (global + link-local), flat list is
        // v4 first then v6, trunk carries its VLAN child.
        let eth0 = &interfaces[1];
        assert_eq!(eth0.state, "up");
        assert_eq!(eth0.mac.as_deref(), Some("aa:bb:cc:dd:ee:ff"));
        assert_eq!(eth0.ipv4, vec!["192.168.1.10/24"]);
        assert_eq!(
            eth0.ipv6,
            vec!["fe80::aabb:ccff:fedd:eeff/64", "fd00::10/64"]
        );
        assert_eq!(
            eth0.addresses,
            vec![
                "192.168.1.10/24",
                "fe80::aabb:ccff:fedd:eeff/64",
                "fd00::10/64"
            ]
        );
        assert_eq!(
            eth0.vlans,
            vec![VlanInfo {
                id: 10,
                name: "eth0.10".into()
            }]
        );

        // VLAN subinterface: its own row with its id and v4 only.
        let vlan = &interfaces[2];
        assert_eq!(vlan.ipv4, vec!["10.0.10.1/24"]);
        assert!(vlan.ipv6.is_empty());
        assert_eq!(
            vlan.vlans,
            vec![VlanInfo {
                id: 10,
                name: "eth0.10".into()
            }]
        );
    }

    #[test]
    fn tolerates_missing_fields_and_unknown_families() {
        let out = r#"[
            {"ifindex": 3, "ifname": "wg0",
             "addr_info": [{"family": "inet", "prefixlen": 32}]},
            {"ifindex": 4, "ifname": "dummy0",
             "addr_info": [{"family": "mpls", "local": "104"}]},
            {"ifindex": 6}
        ]"#;
        let interfaces = parse_interfaces(out).unwrap();
        assert_eq!(interfaces.len(), 2);

        // Missing local address and missing operstate both fall back.
        let wg = &interfaces[0];
        assert_eq!(wg.state, "unknown");
        assert!(wg.addresses.is_empty());
        assert!(wg.ipv4.is_empty() && wg.ipv6.is_empty());
        assert_eq!(wg.mac, None);

        // Unknown families are ignored entirely.
        let dummy = &interfaces[1];
        assert!(dummy.addresses.is_empty());
    }

    #[test]
    fn rejects_unusable_output() {
        assert!(parse_interfaces("not json").is_err());
        assert!(parse_interfaces("[]").unwrap().is_empty());
    }

    #[test]
    fn list_interfaces_runs_ip_json_details() {
        let runner = MockRunner::new(&[("ip", IP_JSON)]);
        let interfaces = list_interfaces(&runner).unwrap();
        assert_eq!(interfaces.len(), 3);
        assert_eq!(runner.calls(), vec!["ip -j -d addr show".to_string()]);

        let runner = MockRunner::new(&[]);
        let reason = list_interfaces(&runner).unwrap_err();
        assert!(reason.contains("ip is not available"), "{reason}");
    }
}
