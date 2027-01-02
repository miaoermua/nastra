//! Startup configuration for nastra-mcp.
//!
//! The server authenticates against the nastra web API with a device token
//! (`Authorization: Bearer <token>`, docs/api.md "设备令牌、会话与账号").
//! The token is read from `NASTRA_MCP_TOKEN`; the API base URL from
//! `NASTRA_MCP_BASE_URL` (default `http://127.0.0.1:8088`).

pub const TOKEN_ENV: &str = "NASTRA_MCP_TOKEN";
pub const BASE_URL_ENV: &str = "NASTRA_MCP_BASE_URL";
pub const DEFAULT_BASE_URL: &str = "http://127.0.0.1:8088";

/// Message returned by every tool call when no device token is configured.
/// The tools fail loudly instead of silently calling the API unauthenticated.
/// Keep the env-var name literal in sync with `TOKEN_ENV` (test below).
pub const MISSING_TOKEN_MESSAGE: &str = concat!(
    "nastra-mcp is not configured: set NASTRA_MCP_TOKEN to a nastra device ",
    "token (docs/api.md, device tokens; create one in the web UI or via ",
    "`nastra login`). Requests are sent as `Authorization: Bearer <token>`."
);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpConfig {
    /// Base URL of the nastra web API, without a trailing slash.
    pub base_url: String,
    /// Device token, `None` when unset or blank.
    pub token: Option<String>,
}

impl McpConfig {
    /// Read configuration from the process environment.
    pub fn from_env() -> Self {
        Self::from_lookup(|key| std::env::var(key).ok())
    }

    /// Build configuration from an arbitrary key/value lookup (testable).
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Self {
        let token = get(TOKEN_ENV)
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
        let base_url = get(BASE_URL_ENV)
            .map(|u| u.trim().trim_end_matches('/').to_string())
            .filter(|u| !u.is_empty())
            .unwrap_or_else(|| DEFAULT_BASE_URL.to_string());
        Self { base_url, token }
    }

    /// Whether tool calls can authenticate against the web API.
    pub fn is_configured(&self) -> bool {
        self.token.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config_from(pairs: &[(&str, &str)]) -> McpConfig {
        McpConfig::from_lookup(move |key| {
            pairs
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| v.to_string())
        })
    }

    #[test]
    fn defaults_without_environment() {
        let cfg = config_from(&[]);
        assert_eq!(cfg.base_url, DEFAULT_BASE_URL);
        assert_eq!(cfg.token, None);
        assert!(!cfg.is_configured());
    }

    #[test]
    fn reads_token_and_base_url() {
        let cfg = config_from(&[
            (TOKEN_ENV, "nst-abc123"),
            (BASE_URL_ENV, "http://nas.local:9000/"),
        ]);
        assert_eq!(cfg.token.as_deref(), Some("nst-abc123"));
        // Trailing slash is normalized away.
        assert_eq!(cfg.base_url, "http://nas.local:9000");
        assert!(cfg.is_configured());
    }

    #[test]
    fn blank_token_counts_as_missing() {
        let cfg = config_from(&[(TOKEN_ENV, "   ")]);
        assert_eq!(cfg.token, None);
        assert!(!cfg.is_configured());
        assert!(MISSING_TOKEN_MESSAGE.contains(TOKEN_ENV));
    }

    #[test]
    fn blank_base_url_falls_back_to_default() {
        let cfg = config_from(&[(BASE_URL_ENV, ""), (TOKEN_ENV, "nst-x")]);
        assert_eq!(cfg.base_url, DEFAULT_BASE_URL);
    }

    #[test]
    fn token_is_trimmed() {
        let cfg = config_from(&[(TOKEN_ENV, "  nst-y  ")]);
        assert_eq!(cfg.token.as_deref(), Some("nst-y"));
    }
}
