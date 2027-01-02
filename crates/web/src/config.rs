//! Server configuration loaded from `/etc/nastra/nastra.toml`, per
//! `docs/config.md`.
//!
//! Precedence for the listen addresses: the `NASTRA_WEB_ADDR` /
//! `NASTRA_WEB_HTTPS_ADDR` environment variables (development and tests)
//! override `server.listen` / `server.https.listen`; a missing config file
//! uses the defaults (HTTP `0.0.0.0:8088`, HTTPS `0.0.0.0:8443`); an
//! unreadable or malformed file falls back to the defaults and reports a
//! warning.

use serde::Deserialize;
use std::path::Path;

/// Default config path from `docs/config.md`.
pub const DEFAULT_CONFIG_PATH: &str = "/etc/nastra/nastra.toml";
/// Default plain HTTP listen address from `docs/config.md`.
pub const DEFAULT_LISTEN: &str = "0.0.0.0:8088";
/// Default HTTPS listen address from `docs/config.md`.
pub const DEFAULT_HTTPS_LISTEN: &str = "0.0.0.0:8443";
/// Environment variable that overrides the configured HTTP listen address.
pub const LISTEN_ENV: &str = "NASTRA_WEB_ADDR";
/// Environment variable that overrides the configured HTTPS listen address.
pub const HTTPS_LISTEN_ENV: &str = "NASTRA_WEB_HTTPS_ADDR";

#[derive(Debug, Deserialize, Default)]
struct FileConfig {
    #[serde(default)]
    server: ServerSection,
}

#[derive(Debug, Deserialize)]
struct ServerSection {
    #[serde(default = "default_listen")]
    listen: String,
    #[serde(default)]
    https: HttpsSection,
}

impl Default for ServerSection {
    fn default() -> Self {
        Self {
            listen: default_listen(),
            https: HttpsSection::default(),
        }
    }
}

#[derive(Debug, Deserialize)]
struct HttpsSection {
    #[serde(default = "default_https_listen")]
    listen: String,
}

impl Default for HttpsSection {
    fn default() -> Self {
        Self {
            listen: default_https_listen(),
        }
    }
}

fn default_listen() -> String {
    DEFAULT_LISTEN.to_string()
}

fn default_https_listen() -> String {
    DEFAULT_HTTPS_LISTEN.to_string()
}

/// Resolved listen addresses for the two always-configured entry points.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerConfig {
    /// Plain HTTP listener address (`server.listen`).
    pub http_listen: String,
    /// HTTPS listener address (`server.https.listen`); only bound while TLS
    /// is enabled in the settings table.
    pub https_listen: String,
    /// Non-fatal configuration problem worth logging at startup.
    pub warning: Option<String>,
}

/// Resolve both listen addresses and an optional warning to log.
pub fn resolve_server_config(
    config_path: &Path,
    http_env: Option<&str>,
    https_env: Option<&str>,
) -> ServerConfig {
    let parsed = match std::fs::read_to_string(config_path) {
        Ok(text) => match toml::from_str::<FileConfig>(&text) {
            Ok(config) => Ok((config.server.listen, config.server.https.listen)),
            Err(e) => Err(format!(
                "failed to parse {}: {e}; using defaults (HTTP {DEFAULT_LISTEN}, HTTPS {DEFAULT_HTTPS_LISTEN})",
                config_path.display()
            )),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Ok((DEFAULT_LISTEN.to_string(), DEFAULT_HTTPS_LISTEN.to_string()))
        }
        Err(e) => Err(format!(
            "failed to read {}: {e}; using defaults (HTTP {DEFAULT_LISTEN}, HTTPS {DEFAULT_HTTPS_LISTEN})",
            config_path.display()
        )),
    };
    let (mut http_listen, mut https_listen, warning) = match parsed {
        Ok((http, https)) => (http, https, None),
        Err(warning) => (
            DEFAULT_LISTEN.to_string(),
            DEFAULT_HTTPS_LISTEN.to_string(),
            Some(warning),
        ),
    };
    if let Some(value) = http_env.map(str::trim).filter(|v| !v.is_empty()) {
        http_listen = value.to_string();
    }
    if let Some(value) = https_env.map(str::trim).filter(|v| !v.is_empty()) {
        https_listen = value.to_string();
    }
    ServerConfig {
        http_listen,
        https_listen,
        warning,
    }
}

/// Resolve just the HTTP listen address (kept for callers that only need the
/// primary entry point).
pub fn resolve_listen(config_path: &Path, env_override: Option<&str>) -> (String, Option<String>) {
    let config = resolve_server_config(config_path, env_override, None);
    (config.http_listen, config.warning)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_uses_defaults_without_warning() {
        let dir = tempfile::tempdir().unwrap();
        let config = resolve_server_config(&dir.path().join("nastra.toml"), None, None);
        assert_eq!(config.http_listen, "0.0.0.0:8088");
        assert_eq!(config.https_listen, "0.0.0.0:8443");
        assert!(config.warning.is_none());
    }

    #[test]
    fn reads_both_listen_addresses_from_config_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nastra.toml");
        std::fs::write(
            &path,
            "[server]\nlisten = \"127.0.0.1:9000\"\n[server.https]\nlisten = \"127.0.0.1:9443\"\n",
        )
        .unwrap();
        let config = resolve_server_config(&path, None, None);
        assert_eq!(config.http_listen, "127.0.0.1:9000");
        assert_eq!(config.https_listen, "127.0.0.1:9443");
        assert!(config.warning.is_none());
    }

    #[test]
    fn config_without_https_section_uses_default_https_port() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nastra.toml");
        std::fs::write(&path, "[server]\nlisten = \"127.0.0.1:9000\"\n").unwrap();
        let config = resolve_server_config(&path, None, None);
        assert_eq!(config.http_listen, "127.0.0.1:9000");
        assert_eq!(config.https_listen, DEFAULT_HTTPS_LISTEN);
    }

    #[test]
    fn config_without_server_section_uses_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nastra.toml");
        std::fs::write(&path, "[logging]\nlevel = \"debug\"\n").unwrap();
        let config = resolve_server_config(&path, None, None);
        assert_eq!(config.http_listen, DEFAULT_LISTEN);
        assert_eq!(config.https_listen, DEFAULT_HTTPS_LISTEN);
        assert!(config.warning.is_none());
    }

    #[test]
    fn env_overrides_beat_config_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nastra.toml");
        std::fs::write(&path, "[server]\nlisten = \"127.0.0.1:9000\"\n").unwrap();
        let config = resolve_server_config(&path, Some("127.0.0.1:18080"), Some("127.0.0.1:18443"));
        assert_eq!(config.http_listen, "127.0.0.1:18080");
        assert_eq!(config.https_listen, "127.0.0.1:18443");
        // Whitespace-only overrides are ignored.
        let config = resolve_server_config(&path, Some("  "), Some(""));
        assert_eq!(config.http_listen, "127.0.0.1:9000");
        assert_eq!(config.https_listen, DEFAULT_HTTPS_LISTEN);
    }

    #[test]
    fn malformed_config_falls_back_with_warning() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nastra.toml");
        std::fs::write(&path, "[server\nlisten = ").unwrap();
        let config = resolve_server_config(&path, None, None);
        assert_eq!(config.http_listen, DEFAULT_LISTEN);
        assert_eq!(config.https_listen, DEFAULT_HTTPS_LISTEN);
        assert!(config.warning.unwrap().contains("failed to parse"));
    }

    #[test]
    fn unreadable_config_path_falls_back_with_warning() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nastra.toml");
        // A directory where the file should be makes read_to_string fail
        // with a non-NotFound error.
        std::fs::create_dir(&path).unwrap();
        let config = resolve_server_config(&path, None, None);
        assert_eq!(config.http_listen, DEFAULT_LISTEN);
        assert!(config.warning.unwrap().contains("failed to read"));
    }
}
