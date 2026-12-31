//! `manifest.toml` parsing and validation, per `docs/modules.md`.
//!
//! No distribution or package-manager names appear here: `requires` entries are
//! namespaced capability names such as `container.docker-api`.

use serde::Deserialize;
use std::collections::HashSet;
use std::fmt;
use std::path::Path;

/// Parse error for a module manifest.
#[derive(Debug, thiserror::Error)]
pub enum ManifestError {
    #[error("invalid TOML: {0}")]
    Toml(#[from] toml::de::Error),
    #[error("invalid manifest: {0}")]
    Validation(String),
}

/// Manifest of a single module (`/usr/share/nastra/modules/<id>/manifest.toml`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Manifest {
    pub id: String,
    pub version: String,
    pub api_version: u32,
    pub name: LocalizedName,
    #[serde(default)]
    pub permissions: Vec<String>,
    #[serde(default)]
    pub providers: Vec<String>,
    #[serde(default)]
    pub conditions: Vec<Condition>,
    #[serde(default)]
    pub window: Option<Window>,
    /// Declared addresses for an external-service module (docs/modules.md:
    /// each service stores its intranet and internet address). Users override
    /// them in settings; the stored value is only the default.
    #[serde(default)]
    pub external: Option<ExternalSection>,
}

/// `[external]` manifest section with the default service addresses.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ExternalSection {
    #[serde(default)]
    pub urls: ExternalUrls,
}

/// Intranet and internet addresses of an external service.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, serde::Serialize)]
pub struct ExternalUrls {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub internal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external: Option<String>,
}

/// Bilingual display name.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LocalizedName {
    pub zh: String,
    pub en: String,
}

/// Runtime condition for a module to be usable.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Condition {
    pub path_exists: Option<String>,
    #[serde(default)]
    pub requires: Vec<String>,
}

/// Default window geometry for the desktop shell.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Window {
    pub width: u32,
    pub height: u32,
}

fn is_kebab_segment(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !s.starts_with('-')
        && !s.ends_with('-')
}

pub fn is_kebab_id(s: &str) -> bool {
    is_kebab_segment(s)
}

fn is_permission_name(s: &str) -> bool {
    let mut parts = s.split('.');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(ns), Some(action), None) => is_kebab_segment(ns) && is_kebab_segment(action),
        _ => false,
    }
}

/// Validate a namespaced capability name: `<namespace>.<name>` or
/// `<namespace>.<group>.<name>`, lowercase ASCII segments separated by single
/// dots, e.g. `container.docker-api` or `storage.fs.detect`.
pub fn is_capability_name(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    match parts.as_slice() {
        [ns, name] => is_kebab_id(ns) && is_kebab_id(name),
        [ns, group, name] => is_kebab_id(ns) && is_kebab_id(group) && is_kebab_id(name),
        _ => false,
    }
}

impl Manifest {
    /// Parse a manifest from TOML text and validate every field.
    pub fn parse(input: &str) -> Result<Self, ManifestError> {
        let manifest: Self = toml::from_str(input)?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Parse a manifest from a `manifest.toml` file.
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self, ManifestError> {
        let text = std::fs::read_to_string(path.as_ref())
            .map_err(|e| ManifestError::Validation(format!("cannot read manifest: {e}")))?;
        Self::parse(&text)
    }

    pub fn validate(&self) -> Result<(), ManifestError> {
        let invalid = |msg: String| ManifestError::Validation(msg);
        if !is_kebab_id(&self.id) {
            return Err(invalid(format!("invalid module id: {}", self.id)));
        }
        if self.version.is_empty() {
            return Err(invalid("version must not be empty".into()));
        }
        if self.api_version == 0 {
            return Err(invalid("api_version must be >= 1".into()));
        }
        if self.name.zh.trim().is_empty() || self.name.en.trim().is_empty() {
            return Err(invalid("name.zh and name.en must not be empty".into()));
        }
        if self.providers.is_empty() {
            return Err(invalid("providers must not be empty".into()));
        }
        let mut providers = HashSet::new();
        for p in &self.providers {
            if !is_kebab_id(p) {
                return Err(invalid(format!("invalid provider name: {p}")));
            }
            if !providers.insert(p.as_str()) {
                return Err(invalid(format!("duplicate provider: {p}")));
            }
        }
        let mut permissions = HashSet::new();
        for p in &self.permissions {
            if !is_permission_name(p) {
                return Err(invalid(format!("invalid permission name: {p}")));
            }
            if !permissions.insert(p.as_str()) {
                return Err(invalid(format!("duplicate permission: {p}")));
            }
        }
        for cond in &self.conditions {
            if cond.path_exists.is_none() && cond.requires.is_empty() {
                return Err(invalid(
                    "condition must specify path_exists or requires".into(),
                ));
            }
            if let Some(path) = &cond.path_exists
                && (!path.starts_with('/') || path.contains(".."))
            {
                return Err(invalid(format!("invalid condition path: {path}")));
            }
            for cap in &cond.requires {
                if !is_capability_name(cap) {
                    return Err(invalid(format!("invalid capability name: {cap}")));
                }
            }
        }
        if let Some(window) = &self.window
            && (window.width == 0 || window.height == 0)
        {
            return Err(invalid("window width and height must be > 0".into()));
        }
        if let Some(external) = &self.external {
            let valid = |url: &Option<String>| {
                url.as_ref()
                    .is_none_or(|u| u.starts_with("http://") || u.starts_with("https://"))
            };
            if !valid(&external.urls.internal) || !valid(&external.urls.external) {
                return Err(invalid(
                    "external urls must start with http:// or https://".into(),
                ));
            }
            if external.urls.internal.is_none() && external.urls.external.is_none() {
                return Err(invalid(
                    "external section needs at least one address".into(),
                ));
            }
        }
        Ok(())
    }

    /// Namespaced capability names required by the manifest's conditions.
    pub fn required_capabilities(&self) -> impl Iterator<Item = &str> {
        self.conditions
            .iter()
            .flat_map(|c| c.requires.iter().map(String::as_str))
    }
}

impl fmt::Display for Manifest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.id, self.version)
    }
}

/// Load all valid manifests from immediate subdirectories of `dir`, each
/// expected to contain `manifest.toml`.
///
/// Returns the manifests sorted by id. Invalid manifests are reported as
/// errors rather than silently skipped, so packaging mistakes surface early.
pub fn load_registry(dir: impl AsRef<Path>) -> Result<Vec<Manifest>, ManifestError> {
    let dir = dir.as_ref();
    let mut manifests = Vec::new();
    let entries = std::fs::read_dir(dir)
        .map_err(|e| ManifestError::Validation(format!("cannot read {}: {e}", dir.display())))?;
    for entry in entries {
        let entry = entry
            .map_err(|e| ManifestError::Validation(format!("invalid directory entry: {e}")))?;
        let path = entry.path().join("manifest.toml");
        if path.is_file() {
            manifests.push(Manifest::from_file(&path)?);
        }
    }
    manifests.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(manifests)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const SAMPLE: &str = r#"
id = "containers"
version = "0.1.0"
api_version = 1
name = { zh = "容器", en = "Containers" }
permissions = ["containers.read", "containers.write"]
providers = ["docker", "external"]

[[conditions]]
path_exists = "/run/docker.sock"
requires = ["container.docker-api"]

[window]
width = 960
height = 640
"#;

    #[test]
    fn parses_documented_example() {
        let m = Manifest::parse(SAMPLE).unwrap();
        assert_eq!(m.id, "containers");
        assert_eq!(m.api_version, 1);
        assert_eq!(m.name.zh, "容器");
        assert_eq!(m.permissions, vec!["containers.read", "containers.write"]);
        assert_eq!(m.providers, vec!["docker", "external"]);
        assert_eq!(m.conditions.len(), 1);
        assert_eq!(m.conditions[0].requires, vec!["container.docker-api"]);
        assert_eq!(m.window.as_ref().unwrap().width, 960);
        assert_eq!(
            m.required_capabilities().collect::<Vec<_>>(),
            vec!["container.docker-api"]
        );
    }

    #[test]
    fn rejects_invalid_capability_names() {
        for bad in [
            "docker",
            "Container.Docker-Api",
            "container.",
            ".docker",
            "a.b.c.d",
            "storage.",
        ] {
            assert!(!is_capability_name(bad), "should reject {bad}");
        }
        assert!(is_capability_name("container.docker-api"));
        assert!(is_capability_name("storage.btrfs"));
        assert!(is_capability_name("virtualization.libvirt"));
        assert!(is_capability_name("logging.journald"));
        // Three-segment names are allowed for grouped capabilities.
        assert!(is_capability_name("storage.fs.detect"));
        assert!(is_capability_name("a.b.c"));
    }

    #[test]
    fn rejects_bad_manifest_fields() {
        let base = SAMPLE.to_string();
        for (old, new) in [
            ("id = \"containers\"", "id = \"Bad_Id\""),
            ("api_version = 1", "api_version = 0"),
            (
                "requires = [\"container.docker-api\"]",
                "requires = [\"docker\"]",
            ),
            (
                "path_exists = \"/run/docker.sock\"",
                "path_exists = \"../etc/passwd\"",
            ),
            ("providers = [\"docker\", \"external\"]", "providers = []"),
            ("width = 960", "width = 0"),
        ] {
            let bad = base.replace(old, new);
            assert!(
                Manifest::parse(&bad).is_err(),
                "should reject replacement {old}"
            );
        }
    }

    #[test]
    fn registry_loader_reads_subdirectories() {
        let dir = tempfile::tempdir().unwrap();
        for (id, name) in [("services", "服务"), ("logs", "日志")] {
            let sub = dir.path().join(id);
            std::fs::create_dir(&sub).unwrap();
            let text = format!(
                "id = \"{id}\"\nversion = \"0.1.0\"\napi_version = 1\nname = {{ zh = \"{name}\", en = \"{id}\" }}\nproviders = [\"builtin\"]\n"
            );
            let mut f = std::fs::File::create(sub.join("manifest.toml")).unwrap();
            f.write_all(text.as_bytes()).unwrap();
        }
        std::fs::create_dir(dir.path().join("empty")).unwrap();
        let loaded = load_registry(dir.path()).unwrap();
        assert_eq!(
            loaded.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["logs", "services"]
        );
    }
}
