//! Format tools for MCP: two-phase format_plan + format_apply.

use rmcp::{model::*, schemars::JsonSchema, Error as McpError};
use serde::{Deserialize, Serialize};
use serde_json::json;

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
/// User must explicitly confirm by setting `confirmed: true`.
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

pub async fn format_plan(args: FormatPlanArgs) -> Result<CallToolResult, McpError> {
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

    // Build the request payload for nastra-web /api/v1/storage/format/plan
    let confirm_token = args.device.rsplit('/').next().unwrap_or(&args.device);
    let payload = json!({
        "device": args.device,
        "fstype": args.fstype,
        "label": args.label,
        "confirm": confirm_token,
    });

    // Call nastra-web API (assumes nastra-web runs locally on :8088)
    let client = reqwest::Client::new();
    let resp = client
        .post("http://127.0.0.1:8088/api/v1/storage/format/plan")
        .json(&payload)
        .send()
        .await
        .map_err(|e| McpError::internal_error(format!("API call failed: {e}"), None))?;

    if !resp.status().is_success() {
        let err_text = resp.text().await.unwrap_or_default();
        return Err(McpError::internal_error(
            format!("Plan failed: {err_text}"),
            None,
        ));
    }

    let plan: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| McpError::internal_error(format!("Parse failed: {e}"), None))?;

    Ok(CallToolResult::success(vec![Content::json(json!({
        "ok": true,
        "message": "Plan created. Review warnings, then call format_apply with confirmed=true.",
        "plan": plan,
        "requires_confirmation": true,
    }))?]))
}

pub async fn format_apply(args: FormatApplyArgs) -> Result<CallToolResult, McpError> {
    // Require explicit confirmation
    if !args.confirmed {
        return Err(McpError::invalid_params(
            "Operation requires explicit user confirmation. Set confirmed=true to proceed.",
            None,
        ));
    }

    let confirm_token = args.device.rsplit('/').next().unwrap_or(&args.device);
    let payload = json!({
        "plan_id": args.plan_id,
        "device": args.device,
        "fstype": args.fstype,
        "label": args.label,
        "confirm": confirm_token,
    });

    let client = reqwest::Client::new();
    let resp = client
        .post("http://127.0.0.1:8088/api/v1/storage/format/apply")
        .json(&payload)
        .send()
        .await
        .map_err(|e| McpError::internal_error(format!("API call failed: {e}"), None))?;

    if !resp.status().is_success() {
        let err_text = resp.text().await.unwrap_or_default();
        return Err(McpError::internal_error(
            format!("Apply failed: {err_text}"),
            None,
        ));
    }

    let result: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| McpError::internal_error(format!("Parse failed: {e}"), None))?;

    Ok(CallToolResult::success(vec![Content::json(json!({
        "ok": true,
        "message": "Format completed successfully.",
        "result": result,
    }))?]))
}
