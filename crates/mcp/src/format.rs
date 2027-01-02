//! Format tools for MCP: two-phase format_plan + format_apply.
//!
//! Both tools call the nastra web API with device-token Bearer auth
//! (docs/api.md "设备令牌、会话与账号"). The web side keeps every existing
//! check — permission, plan fingerprint re-verification, second `confirm`
//! token — so a caller-supplied `confirmed=true` here is convenience only,
//! never a security bypass.

use rmcp::{model::*, schemars::JsonSchema, Error as McpError};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::config::{McpConfig, MISSING_TOKEN_MESSAGE};

/// Phase 1: Create a format plan (safe, read-only).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct FormatPlanArgs {
    /// Block device path (e.g. "/dev/sdb1" or "sdb1").
    pub device: String,
    /// Filesystem type: ext4, xfs, btrfs, vfat.
    pub fstype: String,
    /// Optional volume label (max 32 printable ASCII chars).
    #[serde(default)]
    pub label: Option<String>,
}

/// Phase 2: Apply a previously created plan (DESTRUCTIVE).
/// User must explicitly confirm by setting `confirmed: true`. The web API
/// re-verifies the plan fingerprint and its own `confirm` token regardless.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct FormatApplyArgs {
    /// Plan ID returned by format_plan.
    pub plan_id: String,
    /// Target device (must match plan).
    pub device: String,
    /// Filesystem type (must match plan).
    pub fstype: String,
    /// Optional label (must match plan).
    #[serde(default)]
    pub label: Option<String>,
    /// Explicit user confirmation. Must be true to proceed.
    pub confirmed: bool,
}

/// Resolve the device token, or a clear configuration error when none is set.
/// Never falls back to unauthenticated calls.
fn api_token(cfg: &McpConfig) -> Result<&str, McpError> {
    cfg.token
        .as_deref()
        .ok_or_else(|| McpError::invalid_params(MISSING_TOKEN_MESSAGE.to_string(), None))
}

/// POST `path` on the configured nastra web API with Bearer auth and parse
/// the JSON reply.
async fn api_post(
    cfg: &McpConfig,
    path: &str,
    payload: &serde_json::Value,
    failure_label: &str,
) -> Result<serde_json::Value, McpError> {
    let token = api_token(cfg)?;
    let url = format!("{}{}", cfg.base_url, path);
    let resp = reqwest::Client::new()
        .post(&url)
        .bearer_auth(token)
        .json(payload)
        .send()
        .await
        .map_err(|e| McpError::internal_error(format!("API call failed: {e}"), None))?;

    if !resp.status().is_success() {
        let status = resp.status();
        let err_text = resp.text().await.unwrap_or_default();
        return Err(McpError::internal_error(
            format!("{failure_label} ({status}): {err_text}"),
            None,
        ));
    }

    resp.json()
        .await
        .map_err(|e| McpError::internal_error(format!("Parse failed: {e}"), None))
}

pub async fn format_plan(
    cfg: &McpConfig,
    args: FormatPlanArgs,
) -> Result<CallToolResult, McpError> {
    // Validate fstype early
    let allowed = ["ext4", "xfs", "btrfs", "vfat"];
    if !allowed.contains(&args.fstype.as_str()) {
        return Err(McpError::invalid_params(
            format!(
                "unsupported fstype '{}'; allowed: {}",
                args.fstype,
                allowed.join(", ")
            ),
            None,
        ));
    }

    tracing::info!(
        tool = "format_plan",
        device = %args.device,
        fstype = %args.fstype,
        label = args.label.as_deref().unwrap_or(""),
        target = %cfg.base_url,
        "audit: mcp tool call"
    );

    // Build the request payload for nastra-web /api/v1/storage/format/plan
    let confirm_token = args.device.rsplit('/').next().unwrap_or(&args.device);
    let payload = json!({
        "device": args.device,
        "fstype": args.fstype,
        "label": args.label,
        "confirm": confirm_token,
    });

    let plan = api_post(cfg, "/api/v1/storage/format/plan", &payload, "Plan failed").await?;

    Ok(CallToolResult::success(vec![Content::json(json!({
        "ok": true,
        "message": "Plan created. Review warnings, then call format_apply with confirmed=true.",
        "plan": plan,
        "requires_confirmation": true,
    }))?]))
}

pub async fn format_apply(
    cfg: &McpConfig,
    args: FormatApplyArgs,
) -> Result<CallToolResult, McpError> {
    // Require explicit confirmation. This is UX-level gating only: the web
    // API independently checks permission, plan fingerprint and confirm token.
    if !args.confirmed {
        return Err(McpError::invalid_params(
            "Operation requires explicit user confirmation. Set confirmed=true to proceed.",
            None,
        ));
    }

    tracing::info!(
        tool = "format_apply",
        device = %args.device,
        fstype = %args.fstype,
        label = args.label.as_deref().unwrap_or(""),
        plan_id = %args.plan_id,
        target = %cfg.base_url,
        "audit: mcp tool call"
    );

    let confirm_token = args.device.rsplit('/').next().unwrap_or(&args.device);
    let payload = json!({
        "plan_id": args.plan_id,
        "device": args.device,
        "fstype": args.fstype,
        "label": args.label,
        "confirm": confirm_token,
    });

    let result = api_post(
        cfg,
        "/api/v1/storage/format/apply",
        &payload,
        "Apply failed",
    )
    .await?;

    Ok(CallToolResult::success(vec![Content::json(json!({
        "ok": true,
        "message": "Format completed successfully.",
        "result": result,
    }))?]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;

    /// Minimal one-shot HTTP server: captures the request head, replies with
    /// the given status and JSON body. Returns the captured request head so
    /// tests can assert on the `Authorization` header.
    fn spawn_mock(respond_json: &'static str) -> (String, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let reader = BufReader::new(stream.try_clone().unwrap());
            let mut head = String::new();
            for line in reader
                .lines()
                .take_while(|l| !matches!(l, Ok(l) if l.is_empty()))
            {
                head.push_str(&line.unwrap());
                head.push('\n');
            }
            let _ = tx.send(head);
            let body = respond_json.as_bytes();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n",
                body.len()
            )
            .unwrap();
            stream.write_all(body).unwrap();
            stream.flush().unwrap();
        });
        (format!("http://{addr}"), rx)
    }

    fn plan_args() -> FormatPlanArgs {
        FormatPlanArgs {
            device: "/dev/sdb1".into(),
            fstype: "ext4".into(),
            label: None,
        }
    }

    #[tokio::test]
    async fn missing_token_fails_loudly() {
        let cfg = McpConfig {
            base_url: "http://127.0.0.1:1".into(),
            token: None,
        };
        let err = format_plan(&cfg, plan_args()).await.unwrap_err();
        let text = format!("{err:?}");
        assert!(
            text.contains("NASTRA_MCP_TOKEN"),
            "error must name the env var: {text}"
        );
        // apply behaves the same
        let err = format_apply(
            &cfg,
            FormatApplyArgs {
                plan_id: "p1".into(),
                device: "/dev/sdb1".into(),
                fstype: "ext4".into(),
                label: None,
                confirmed: true,
            },
        )
        .await
        .unwrap_err();
        assert!(format!("{err:?}").contains("NASTRA_MCP_TOKEN"));
    }

    #[tokio::test]
    async fn requests_carry_bearer_token() {
        let (base_url, rx) = spawn_mock(r#"{"plan_id":"plan-1"}"#);
        let cfg = McpConfig {
            base_url,
            token: Some("nst-testtoken".into()),
        };
        let result = format_plan(&cfg, plan_args())
            .await
            .expect("call must succeed");
        // Response was parsed and surfaced to the caller.
        let text = format!("{result:?}");
        assert!(text.contains("plan-1"), "{text}");

        let head = rx.recv().unwrap();
        let expected = format!("authorization: bearer {}", cfg.token.clone().unwrap());
        assert!(
            head.to_lowercase().contains(&expected),
            "request head missing Bearer header: {head}"
        );
        assert!(head.contains("/api/v1/storage/format/plan"));
    }

    #[tokio::test]
    async fn apply_requires_confirmed_before_any_call() {
        // No server involved: confirmed=false must fail before touching the network.
        let cfg = McpConfig {
            base_url: "http://127.0.0.1:1".into(),
            token: Some("nst-testtoken".into()),
        };
        let err = format_apply(
            &cfg,
            FormatApplyArgs {
                plan_id: "p1".into(),
                device: "/dev/sdb1".into(),
                fstype: "ext4".into(),
                label: None,
                confirmed: false,
            },
        )
        .await
        .unwrap_err();
        assert!(format!("{err:?}").contains("confirmed=true"));
    }
}
