//! Share protocol descriptors (`docs/modules.md` "共享", `docs/api.md` "共享").
//!
//! This is the only place that knows the systemd unit names behind the SMB
//! and NFS protocols. Nastra never installs packages and never edits
//! `smb.conf` or `/etc/exports` itself: switching a protocol only
//! enables/starts or stops/disables the distribution's unit. The capability
//! (`sharing.samba` / `sharing.nfs`) decides whether the backend is
//! installed at all; when it is not, the protocol is reported as
//! `unmanaged` instead of erroring.

use serde::{Deserialize, Serialize};

/// Share protocol id used in URLs and plan targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShareProtocol {
    Smb,
    Nfs,
}

impl ShareProtocol {
    /// Every known protocol, in display order.
    pub const ALL: [ShareProtocol; 2] = [ShareProtocol::Smb, ShareProtocol::Nfs];

    pub fn id(self) -> &'static str {
        match self {
            ShareProtocol::Smb => "smb",
            ShareProtocol::Nfs => "nfs",
        }
    }

    /// Parse a protocol id from a URL segment; `None` for anything unknown.
    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "smb" => Some(ShareProtocol::Smb),
            "nfs" => Some(ShareProtocol::Nfs),
            _ => None,
        }
    }

    /// Capability name probed to decide whether the backend is installed.
    pub fn capability(self) -> &'static str {
        match self {
            ShareProtocol::Smb => "sharing.samba",
            ShareProtocol::Nfs => "sharing.nfs",
        }
    }

    /// Candidate systemd units, first existing one wins (Debian/Ubuntu ship
    /// `smbd.service`, Fedora/openSUSE/Arch ship `smb.service`).
    pub fn candidate_units(self) -> &'static [&'static str] {
        match self {
            ShareProtocol::Smb => &["smbd.service", "smb.service"],
            ShareProtocol::Nfs => &["nfs-server.service"],
        }
    }

    /// Human-facing protocol label.
    pub fn label(self) -> &'static str {
        match self {
            ShareProtocol::Smb => "SMB",
            ShareProtocol::Nfs => "NFS",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_by_id_rejects_unknown_ids() {
        assert_eq!(ShareProtocol::from_id("smb"), Some(ShareProtocol::Smb));
        assert_eq!(ShareProtocol::from_id("nfs"), Some(ShareProtocol::Nfs));
        assert_eq!(ShareProtocol::from_id("ftp"), None);
        assert_eq!(ShareProtocol::from_id(""), None);
        assert_eq!(ShareProtocol::from_id("SMB"), None, "ids are lowercase");
    }

    #[test]
    fn round_trips_through_the_url_id() {
        for protocol in ShareProtocol::ALL {
            assert_eq!(
                ShareProtocol::from_id(protocol.id()),
                Some(protocol),
                "{}",
                protocol.id()
            );
        }
    }

    #[test]
    fn smb_prefers_smbd_and_nfs_uses_nfs_server() {
        assert_eq!(
            ShareProtocol::Smb.candidate_units(),
            &["smbd.service", "smb.service"]
        );
        assert_eq!(
            ShareProtocol::Nfs.candidate_units(),
            &["nfs-server.service"]
        );
    }

    #[test]
    fn capabilities_match_the_registry_names() {
        let registry = crate::capability::CapabilityRegistry::builtin().unwrap();
        for protocol in ShareProtocol::ALL {
            assert!(
                registry.get(protocol.capability()).is_some(),
                "{} must exist in the capability registry",
                protocol.capability()
            );
        }
    }

    #[test]
    fn ids_are_stable_and_lowercase() {
        assert_eq!(ShareProtocol::Smb.id(), "smb");
        assert_eq!(ShareProtocol::Nfs.id(), "nfs");
        assert_eq!(ShareProtocol::Smb.label(), "SMB");
        assert_eq!(ShareProtocol::Nfs.label(), "NFS");
    }
}
