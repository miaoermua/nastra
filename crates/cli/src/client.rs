//! HTTP client abstraction so command logic is unit-testable without a server.

use serde_json::Value;

/// Exit codes from `docs/cli.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitCode {
    Ok = 0,
    OperationFailed = 1,
    ArgumentError = 2,
    ConnectionError = 3,
    PermissionDenied = 4,
}

impl From<ExitCode> for u8 {
    fn from(code: ExitCode) -> Self {
        code as u8
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub body: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ClientError {
    #[error("cannot connect to {host}: {detail}")]
    Connection { host: String, detail: String },
    #[error("api error {code}: {message}")]
    Api { code: String, message: String },
    #[error("invalid response: {0}")]
    InvalidResponse(String),
}

/// Minimal HTTP client trait covering the v0.1 command set.
pub trait ApiClient {
    fn get(&self, path: &str) -> Result<Response, ClientError>;
    fn post(&self, path: &str, body: Option<&Value>) -> Result<Response, ClientError>;
    fn patch(&self, path: &str, body: &Value) -> Result<Response, ClientError>;
}

/// Convert an API error body into the CLI exit code mandated by `docs/cli.md`.
pub fn exit_code_for(error: &ClientError) -> ExitCode {
    match error {
        ClientError::Connection { .. } => ExitCode::ConnectionError,
        ClientError::Api { code, .. } => match code.as_str() {
            "UNAUTHORIZED" | "FORBIDDEN" => ExitCode::PermissionDenied,
            _ => ExitCode::OperationFailed,
        },
        ClientError::InvalidResponse(_) => ExitCode::OperationFailed,
    }
}

/// Parse an API response into a Result, checking `{code, message, request_id}`.
pub fn check_response(response: Response) -> Result<Value, ClientError> {
    if (200..300).contains(&response.status) {
        return Ok(response.body);
    }
    let code = response
        .body
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or("INTERNAL")
        .to_string();
    let message = response
        .body
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("request failed")
        .to_string();
    Err(ClientError::Api { code, message })
}

/// Real HTTP client using `curl` so the CLI needs no TLS/HTTP crate stack in
/// the v0.1 skeleton. It speaks the same `/api/v1` routes as the Web UI.
pub struct CurlClient {
    pub host: String,
    pub token: Option<String>,
}

/// Stored credentials from `nastra login`: `(host, token)` when present.
pub fn stored_login() -> Option<(String, String)> {
    let dir = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            let home = std::env::var_os("HOME").unwrap_or_default();
            std::path::PathBuf::from(home).join(".config")
        })
        .join("nastra");
    let host = std::fs::read_to_string(dir.join("host")).ok()?;
    let token = std::fs::read_to_string(dir.join("token")).ok()?;
    let host = host.trim().to_string();
    let token = token.trim().to_string();
    if host.is_empty() || token.is_empty() {
        return None;
    }
    Some((host, token))
}

impl CurlClient {
    pub fn new(host: impl Into<String>) -> Self {
        let mut host = host.into();
        if !host.starts_with("http://") && !host.starts_with("https://") {
            host = format!("http://{host}");
        }
        Self { host, token: None }
    }

    /// Attach a device token from `nastra login`.
    pub fn with_token(mut self, token: Option<String>) -> Self {
        self.token = token;
        self
    }

    fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Response, ClientError> {
        let url = format!("{}{}", self.host.trim_end_matches('/'), path);
        let mut cmd = std::process::Command::new("curl");
        cmd.arg("--silent")
            .arg("--show-error")
            .arg("--max-time")
            .arg("30")
            .arg("--request")
            .arg(method)
            .arg("--write-out")
            .arg("\n%{http_code}")
            .arg(&url);
        if let Some(token) = &self.token {
            cmd.arg("--header")
                .arg(format!("Authorization: Bearer {token}"));
        }
        if let Some(body) = body {
            cmd.arg("--header")
                .arg("Content-Type: application/json")
                .arg("--data-binary")
                .arg(body.to_string());
        }
        let output = cmd.output().map_err(|e| ClientError::Connection {
            host: self.host.clone(),
            detail: e.to_string(),
        })?;
        if !output.status.success() {
            return Err(ClientError::Connection {
                host: self.host.clone(),
                detail: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            });
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let (body_text, status_text) = text
            .rsplit_once('\n')
            .ok_or_else(|| ClientError::InvalidResponse("missing HTTP status".into()))?;
        let status: u16 = status_text
            .trim()
            .parse()
            .map_err(|_| ClientError::InvalidResponse("invalid HTTP status".into()))?;
        let body: Value = serde_json::from_str(body_text.trim())
            .unwrap_or_else(|_| Value::String(body_text.trim().to_string()));
        Ok(Response { status, body })
    }
}

impl ApiClient for CurlClient {
    fn get(&self, path: &str) -> Result<Response, ClientError> {
        self.request("GET", path, None)
    }

    fn post(&self, path: &str, body: Option<&Value>) -> Result<Response, ClientError> {
        self.request("POST", path, body)
    }

    fn patch(&self, path: &str, body: &Value) -> Result<Response, ClientError> {
        self.request("PATCH", path, Some(body))
    }
}
