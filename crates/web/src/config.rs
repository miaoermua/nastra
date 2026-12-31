//! Server configuration loaded from `/etc/nastra/nastra.toml`, per
//! `docs/config.md`.
//!
//! Precedence for the listen address: the `NASTRA_WEB_ADDR` environment
//! variable (development and tests) overrides `server.listen`; a missing
//! config file uses the default; an unreadable or malformed file falls back to
//! the default and reports a warning.

use serde::Deserialize;
use std::path::Path;

/// Default config path from `docs/config.md`.
pub const DEFAULT_CONFIG_PATH: &str = "/etc/nastra/nastra.toml";
/// Default listen address from `docs/config.md`.
pub const DEFAULT_LISTEN: &str = "0.0.0.0:8443";
/// Environment variable that overrides the configured listen address.
pub const LISTEN_ENV: &str = "NASTRA_WEB_ADDR";

#[derive(Debug, Deserialize, Default)]
struct FileConfig {
    #[serde(default)]
    server: ServerSection,
}

#[derive(Debug, Deserialize)]
struct ServerSection {
    #[serde(default = "default_listen")]
    listen: String,
}

impl Default for ServerSection {
    fn default() -> Self {
        Self {
            listen: default_listen(),
        }
    }
}

fn default_listen() -> String {
    DEFAULT_LISTEN.to_string()
}

/// Resolve the listen address and an optional warning to log.
pub fn resolve_listen(config_path: &Path, env_override: Option<&str>) -> (String, Option<String>) {
    if let Some(value) = env_override.map(str::trim).filter(|v| !v.is_empty()) {
        return (value.to_string(), None);
    }
    match std::fs::read_to_string(config_path) {
        Ok(text) => match toml::from_str::<FileConfig>(&text) {
            Ok(config) => (config.server.listen, None),
            Err(e) => (
                DEFAULT_LISTEN.to_string(),
                Some(format!(
                    "failed to parse {}: {e}; using default listen {DEFAULT_LISTEN}",
                    config_path.display()
                )),
            ),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (DEFAULT_LISTEN.to_string(), None),
        Err(e) => (
            DEFAULT_LISTEN.to_string(),
            Some(format!(
                "failed to read {}: {e}; using default listen {DEFAULT_LISTEN}",
                config_path.display()
            )),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_uses_default_without_warning() {
        let dir = tempfile::tempdir().unwrap();
        let (listen, warning) = resolve_listen(&dir.path().join("nastra.toml"), None);
        assert_eq!(listen, "0.0.0.0:8443");
        assert!(warning.is_none());
    }

    #[test]
    fn reads_server_listen_from_config_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nastra.toml");
        std::fs::write(
            &path,
            "[server]\nlisten = \"127.0.0.1:9000\"\nsession_ttl_days = 7\n",
        )
        .unwrap();
        let (listen, warning) = resolve_listen(&path, None);
        assert_eq!(listen, "127.0.0.1:9000");
        assert!(warning.is_none());
    }

    #[test]
    fn config_without_server_section_uses_default() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nastra.toml");
        std::fs::write(&path, "[logging]\nlevel = \"debug\"\n").unwrap();
        let (listen, warning) = resolve_listen(&path, None);
        assert_eq!(listen, DEFAULT_LISTEN);
        assert!(warning.is_none());
    }

    #[test]
    fn env_override_beats_config_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nastra.toml");
        std::fs::write(&path, "[server]\nlisten = \"127.0.0.1:9000\"\n").unwrap();
        let (listen, warning) = resolve_listen(&path, Some("127.0.0.1:18080"));
        assert_eq!(listen, "127.0.0.1:18080");
        assert!(warning.is_none());
        // Whitespace-only override is ignored.
        let (listen, _) = resolve_listen(&path, Some("  "));
        assert_eq!(listen, "127.0.0.1:9000");
    }

    #[test]
    fn malformed_config_falls_back_with_warning() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nastra.toml");
        std::fs::write(&path, "[server\nlisten = ").unwrap();
        let (listen, warning) = resolve_listen(&path, None);
        assert_eq!(listen, DEFAULT_LISTEN);
        assert!(warning.unwrap().contains("failed to parse"));
    }

    #[test]
    fn unreadable_config_path_falls_back_with_warning() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nastra.toml");
        // A directory where the file should be makes read_to_string fail
        // with a non-NotFound error.
        std::fs::create_dir(&path).unwrap();
        let (listen, warning) = resolve_listen(&path, None);
        assert_eq!(listen, DEFAULT_LISTEN);
        assert!(warning.unwrap().contains("failed to read"));
    }
}
