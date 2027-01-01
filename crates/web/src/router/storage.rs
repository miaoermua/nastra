//! Storage routes (`docs/api.md`, "设置页端点" and "同步规则").
//!
//! - `GET /api/v1/storage/disks` — block devices with partitions and SMART
//! - `GET /api/v1/storage/smart` — SMART summary per device
//! - `GET /api/v1/storage/arrays` — mdadm arrays and ZFS pools
//! - `GET /api/v1/storage/filesystems` — mounted filesystems
//! - `GET|POST /api/v1/storage/sync`, `GET|PATCH|DELETE
//!   /api/v1/storage/sync/{id}` — sync rule CRUD
//! - `POST /api/v1/storage/sync/{id}/plan` — rsync dry-run plan
//! - `POST /api/v1/storage/sync/{id}/apply` — apply a plan as a job
//!
//! The same sync handlers are also mounted under
//! `/api/v1/modules/sync/rules` for the web settings page. All host probing
//! goes through `nastra-platform` (`lsblk`, `smartctl`, `mdadm`, `findmnt`).

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use nastra_core::StoredPlan;
use nastra_core::db::{SyncRule, SyncRuleInput};
use nastra_platform::{
    self as platform, DiskInfo, ItemizeSummary, SmartInfo, SystemRunner, list_arrays, list_disks,
    list_filesystems, list_physical_disks, parse_itemize, smart_detail_for, smart_for,
};
use nastra_protocol::{ErrorCode, JobStatus, PlanStep};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::SystemTime;

use crate::err;
use crate::router::files::resolve_allowed_path;
use crate::router::{
    PERM_STORAGE_READ, PERM_STORAGE_WRITE, authorize, authorize_csrf, db_error, now_seconds,
};
use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/storage/disks", get(disks))
        .route("/api/v1/storage/disks/{name}/smart", get(disk_smart))
        .route("/api/v1/storage/smart", get(smart))
        .route("/api/v1/storage/arrays", get(arrays))
        .route("/api/v1/storage/filesystems", get(filesystems))
        .route("/api/v1/storage/sync", get(list_rules).post(create_rule))
        .route(
            "/api/v1/storage/sync/{id}",
            get(rule_detail).patch(update_rule).delete(delete_rule),
        )
        .route("/api/v1/storage/sync/{id}/plan", post(plan_rule))
        .route("/api/v1/storage/sync/{id}/apply", post(apply_rule))
        // Settings page aliases (docs/api.md "同步规则").
        .route(
            "/api/v1/modules/sync/rules",
            get(list_rules).post(create_rule),
        )
        .route(
            "/api/v1/modules/sync/rules/{id}",
            patch(update_rule).delete(delete_rule),
        )
}

// --- storage probes --------------------------------------------------------

/// Disk entry as served by `GET /api/v1/storage/disks`: the probed device
/// plus its SMART summary.
#[derive(Debug, Clone, Serialize)]
pub struct DiskView {
    #[serde(flatten)]
    pub disk: DiskInfo,
    pub smart: SmartInfo,
}

#[derive(Debug, Serialize)]
struct DisksBody {
    disks: Vec<DiskView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    warning: Option<String>,
}

#[derive(Debug, Serialize)]
struct SmartBody {
    smart: Vec<SmartEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    warning: Option<String>,
}

/// One row of `GET /api/v1/storage/smart`.
#[derive(Debug, Serialize)]
pub struct SmartEntry {
    pub id: String,
    pub path: String,
    pub health: platform::SmartHealth,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature_c: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub power_on_hours: Option<u64>,
}

/// Collect disks and their SMART summaries on a blocking thread.
async fn probe_disks() -> Result<(Vec<DiskView>, Option<String>), String> {
    tokio::task::spawn_blocking(|| {
        let runner = SystemRunner;
        match list_disks(&runner) {
            Ok(disks) => Ok((
                disks
                    .into_iter()
                    .map(|disk| {
                        let smart = smart_for(&runner, &disk.path);
                        DiskView { disk, smart }
                    })
                    .collect(),
                None,
            )),
            Err(reason) => Err(reason),
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

/// `GET /api/v1/storage/disks`
pub(crate) async fn disks(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = authorize(&headers, &state, PERM_STORAGE_READ).await {
        return resp;
    }
    match probe_disks().await {
        Ok((disks, _)) => Json(DisksBody {
            disks,
            warning: None,
        })
        .into_response(),
        Err(reason) => {
            tracing::debug!(%reason, "storage probe unavailable");
            (
                StatusCode::OK,
                Json(DisksBody {
                    disks: Vec::new(),
                    warning: Some(reason),
                }),
            )
                .into_response()
        }
    }
}

/// `GET /api/v1/storage/smart`
pub(crate) async fn smart(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = authorize(&headers, &state, PERM_STORAGE_READ).await {
        return resp;
    }
    match probe_disks().await {
        Ok((disks, _)) => Json(SmartBody {
            smart: disks
                .into_iter()
                .map(|view| SmartEntry {
                    id: view.disk.id.clone(),
                    path: view.disk.path.clone(),
                    health: view.smart.health,
                    temperature_c: view.smart.temperature_c,
                    power_on_hours: view.smart.power_on_hours,
                })
                .collect(),
            warning: None,
        })
        .into_response(),
        Err(reason) => (
            StatusCode::OK,
            Json(SmartBody {
                smart: Vec::new(),
                warning: Some(reason),
            }),
        )
            .into_response(),
    }
}

/// `GET /api/v1/storage/arrays`
pub(crate) async fn arrays(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = authorize(&headers, &state, PERM_STORAGE_READ).await {
        return resp;
    }
    let arrays = tokio::task::spawn_blocking(|| list_arrays(&SystemRunner)).await;
    match arrays {
        Ok(arrays) => Json(serde_json::json!({ "arrays": arrays })).into_response(),
        Err(e) => {
            tracing::warn!(error = %e, "array probe failed");
            Json(serde_json::json!({ "arrays": [] })).into_response()
        }
    }
}

/// `GET /api/v1/storage/disks/{name}/smart` — full parsed SMART report for
/// one physical disk. Uses `smartctl -n standby` so a sleeping disk is not
/// woken; in that case `smart.power_state` is `standby` and the attribute
/// list stays empty.
pub(crate) async fn disk_smart(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    if let Err(resp) = authorize(&headers, &state, PERM_STORAGE_READ).await {
        return resp;
    }
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric()) {
        return err(
            StatusCode::BAD_REQUEST,
            ErrorCode::InvalidRequest,
            format!("invalid disk name {name:?}"),
        );
    }
    let lookup = name.clone();
    let probe = tokio::task::spawn_blocking(move || {
        list_physical_disks(std::path::Path::new("/sys"))
            .into_iter()
            .find(|disk| disk.name == lookup)
    })
    .await;
    let disk = match probe {
        Ok(Some(disk)) => disk,
        Ok(None) => {
            return err(
                StatusCode::NOT_FOUND,
                ErrorCode::InvalidRequest,
                format!("disk {name} not found"),
            );
        }
        Err(error) => {
            tracing::warn!(%error, "disk lookup task failed");
            return err(
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                "cannot probe disk",
            );
        }
    };
    if !std::path::Path::new(&disk.path).exists() {
        return err(
            StatusCode::SERVICE_UNAVAILABLE,
            ErrorCode::Unsupported,
            format!("device {} is not available", disk.path),
        );
    }
    let device = disk.path.clone();
    let detail =
        tokio::task::spawn_blocking(move || smart_detail_for(&SystemRunner, &device)).await;
    match detail {
        Ok(Some(smart)) => Json(serde_json::json!({
            "name": disk.name,
            "path": disk.path,
            "model": disk.model,
            "size_bytes": disk.size_bytes,
            "rotational": disk.rotational,
            "smart": smart,
        }))
        .into_response(),
        Ok(None) => err(
            StatusCode::SERVICE_UNAVAILABLE,
            ErrorCode::Unsupported,
            format!("SMART data is not available for {name}"),
        ),
        Err(error) => {
            tracing::warn!(%error, "disk SMART probe task failed");
            err(
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                "cannot probe SMART data",
            )
        }
    }
}

/// `GET /api/v1/storage/filesystems`
pub(crate) async fn filesystems(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = authorize(&headers, &state, PERM_STORAGE_READ).await {
        return resp;
    }
    let probed = tokio::task::spawn_blocking(|| list_filesystems(&SystemRunner)).await;
    match probed {
        Ok(Ok(filesystems)) => {
            Json(serde_json::json!({ "filesystems": filesystems })).into_response()
        }
        Ok(Err(reason)) => Json(serde_json::json!({
            "filesystems": [],
            "warning": reason,
        }))
        .into_response(),
        Err(e) => {
            tracing::warn!(error = %e, "filesystem probe failed");
            Json(serde_json::json!({ "filesystems": [] })).into_response()
        }
    }
}

// --- sync rules ------------------------------------------------------------

/// Target of a sync rule (`docs/api.md`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncTarget {
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

/// Sync rule as served to clients.
#[derive(Debug, Clone, Serialize)]
pub struct SyncRuleView {
    pub id: String,
    pub name: String,
    pub source: String,
    pub target: SyncTarget,
    pub delete_extra: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_run_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_result: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<u64>,
}

impl From<SyncRule> for SyncRuleView {
    fn from(rule: SyncRule) -> Self {
        let target = if rule.target_kind == "remote" {
            SyncTarget {
                kind: rule.target_kind.clone(),
                path: None,
                host: Some(rule.destination.clone()),
            }
        } else {
            SyncTarget {
                kind: rule.target_kind.clone(),
                path: Some(rule.destination.clone()),
                host: None,
            }
        };
        Self {
            name: rule.name.unwrap_or_else(|| rule.id.clone()),
            id: rule.id,
            source: rule.source,
            target,
            delete_extra: rule.delete_extra,
            last_run_at: rule.last_success_at,
            last_result: rule.last_result,
            created_at: Some(rule.created_at),
        }
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct CreateRuleBody {
    id: Option<String>,
    name: Option<String>,
    source: String,
    target: SyncTarget,
    #[serde(default)]
    delete_extra: bool,
    #[serde(default = "default_enabled")]
    enabled: bool,
}

fn default_enabled() -> bool {
    true
}

#[derive(Debug, Deserialize)]
pub(crate) struct UpdateRuleBody {
    name: Option<String>,
    source: Option<String>,
    target: Option<SyncTarget>,
    delete_extra: Option<bool>,
    enabled: Option<bool>,
}

/// Validate a rule id: lowercase letters, digits, `-` and `_`, not empty.
pub fn valid_rule_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

/// Turn a request target into `(kind, destination)` stored in the database.
fn target_fields(target: &SyncTarget) -> Result<(String, String), Response> {
    let kind = target.kind.as_str();
    match kind {
        "local" => match target.path.as_deref().map(str::trim) {
            Some(path) if !path.is_empty() => Ok(("local".into(), path.to_string())),
            _ => Err(err(
                StatusCode::BAD_REQUEST,
                ErrorCode::InvalidRequest,
                "local target needs a path",
            )),
        },
        "remote" => Err(err(
            StatusCode::NOT_IMPLEMENTED,
            ErrorCode::NotImplemented,
            "remote sync targets are not implemented in this version",
        )),
        other => Err(err(
            StatusCode::BAD_REQUEST,
            ErrorCode::InvalidRequest,
            format!("unknown target kind: {other}"),
        )),
    }
}

fn invalid(message: impl Into<String>) -> Response {
    err(StatusCode::BAD_REQUEST, ErrorCode::InvalidRequest, message)
}

fn check_source_path(value: &str) -> Result<(), Response> {
    if value.trim().is_empty() {
        return Err(invalid("source must not be empty"));
    }
    if value.contains("..") || value.starts_with('/') {
        return Err(invalid(
            "source must be a <root-id>/<relative path> without '..'",
        ));
    }
    Ok(())
}

fn rule_input(
    id: String,
    name: Option<String>,
    source: String,
    kind: String,
    destination: String,
    delete_extra: bool,
    enabled: bool,
) -> SyncRuleInput {
    SyncRuleInput {
        id,
        name,
        source,
        destination,
        target_kind: kind,
        delete_extra,
        enabled,
    }
}

/// `GET /api/v1/storage/sync` — list rules
pub(crate) async fn list_rules(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = authorize(&headers, &state, PERM_STORAGE_READ).await {
        return resp;
    }
    match state.db.list_sync_rules().await {
        Ok(rules) => {
            let views: Vec<SyncRuleView> = rules.into_iter().map(SyncRuleView::from).collect();
            Json(serde_json::json!({ "rules": views })).into_response()
        }
        Err(e) => db_error(e),
    }
}

/// `GET /api/v1/storage/sync/{id}`
pub(crate) async fn rule_detail(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = authorize(&headers, &state, PERM_STORAGE_READ).await {
        return resp;
    }
    match state.db.sync_rule_by_id(&id).await {
        Ok(Some(rule)) => Json(SyncRuleView::from(rule)).into_response(),
        Ok(None) => err(
            StatusCode::NOT_FOUND,
            ErrorCode::ServiceNotFound,
            format!("sync rule {id} not found"),
        ),
        Err(e) => db_error(e),
    }
}

/// `POST /api/v1/storage/sync`
pub(crate) async fn create_rule(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<CreateRuleBody>,
) -> Response {
    if let Err(resp) = authorize_csrf(&headers, &state, PERM_STORAGE_WRITE).await {
        return resp;
    }
    let id = body
        .id
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| format!("sync-{}", uuid::Uuid::new_v4().simple()));
    if !valid_rule_id(&id) {
        return invalid("rule id must be lowercase letters, digits, '-' or '_'");
    }
    if let Err(resp) = check_source_path(&body.source) {
        return resp;
    }
    let (kind, destination) = match target_fields(&body.target) {
        Ok(pair) => pair,
        Err(resp) => return resp,
    };
    match state.db.sync_rule_by_id(&id).await {
        Ok(Some(_)) => {
            return err(
                StatusCode::CONFLICT,
                ErrorCode::InvalidRequest,
                format!("sync rule {id} already exists"),
            );
        }
        Ok(None) => {}
        Err(e) => return db_error(e),
    }
    let input = rule_input(
        id.clone(),
        body.name,
        body.source.trim().to_string(),
        kind,
        destination,
        body.delete_extra,
        body.enabled,
    );
    if let Err(e) = state.db.create_sync_rule(&input, now_seconds()).await {
        return db_error(e);
    }
    match state.db.sync_rule_by_id(&id).await {
        Ok(Some(rule)) => (StatusCode::CREATED, Json(SyncRuleView::from(rule))).into_response(),
        Ok(None) => invalid("sync rule disappeared after creation"),
        Err(e) => db_error(e),
    }
}

/// `PATCH /api/v1/storage/sync/{id}`
pub(crate) async fn update_rule(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<UpdateRuleBody>,
) -> Response {
    if let Err(resp) = authorize_csrf(&headers, &state, PERM_STORAGE_WRITE).await {
        return resp;
    }
    let Some(existing) = (match state.db.sync_rule_by_id(&id).await {
        Ok(rule) => rule,
        Err(e) => return db_error(e),
    }) else {
        return err(
            StatusCode::NOT_FOUND,
            ErrorCode::ServiceNotFound,
            format!("sync rule {id} not found"),
        );
    };
    let source = match body.source {
        Some(source) => {
            if let Err(resp) = check_source_path(&source) {
                return resp;
            }
            source.trim().to_string()
        }
        None => existing.source.clone(),
    };
    let (kind, destination) = match body.target {
        Some(target) => match target_fields(&target) {
            Ok(pair) => pair,
            Err(resp) => return resp,
        },
        None => (existing.target_kind.clone(), existing.destination.clone()),
    };
    let input = rule_input(
        id.clone(),
        body.name.or(existing.name.clone()),
        source,
        kind,
        destination,
        body.delete_extra.unwrap_or(existing.delete_extra),
        body.enabled.unwrap_or(existing.enabled),
    );
    match state.db.update_sync_rule(&input).await {
        Ok(true) => {}
        Ok(false) => {
            return err(
                StatusCode::NOT_FOUND,
                ErrorCode::ServiceNotFound,
                format!("sync rule {id} not found"),
            );
        }
        Err(e) => return db_error(e),
    }
    match state.db.sync_rule_by_id(&id).await {
        Ok(Some(rule)) => Json(SyncRuleView::from(rule)).into_response(),
        Ok(None) => invalid("sync rule disappeared after update"),
        Err(e) => db_error(e),
    }
}

/// `DELETE /api/v1/storage/sync/{id}`
pub(crate) async fn delete_rule(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = authorize_csrf(&headers, &state, PERM_STORAGE_WRITE).await {
        return resp;
    }
    match state.db.delete_sync_rule(&id).await {
        Ok(true) => Json(serde_json::json!({ "ok": true, "id": id })).into_response(),
        Ok(false) => err(
            StatusCode::NOT_FOUND,
            ErrorCode::ServiceNotFound,
            format!("sync rule {id} not found"),
        ),
        Err(e) => db_error(e),
    }
}

/// Fingerprint of a rule, used to detect stale sync plans.
fn rule_fingerprint(rule: &SyncRule) -> String {
    format!(
        "{}:{}->{}:{}:{}",
        rule.id, rule.source, rule.destination, rule.target_kind, rule.delete_extra
    )
}

/// Resolve a rule's source and target inside the allowed roots.
fn resolve_rule_paths(state: &AppState, rule: &SyncRule) -> Result<(PathBuf, PathBuf), Response> {
    let source = resolve_allowed_path(state, &rule.source)
        .map_err(|e| e.response())?
        .absolute;
    let target_rel = rule
        .destination
        .strip_prefix('/')
        .unwrap_or(&rule.destination);
    let target = resolve_allowed_path(state, target_rel)
        .map_err(|e| e.response())?
        .absolute;
    Ok((source, target))
}

/// `POST /api/v1/storage/sync/{id}/plan` — rsync dry-run, returns the
/// itemize summary and a plan id that `/apply` consumes.
pub(crate) async fn plan_rule(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let session = match authorize_csrf(&headers, &state, PERM_STORAGE_WRITE).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let rule = match state.db.sync_rule_by_id(&id).await {
        Ok(Some(rule)) => rule,
        Ok(None) => {
            return err(
                StatusCode::NOT_FOUND,
                ErrorCode::ServiceNotFound,
                format!("sync rule {id} not found"),
            );
        }
        Err(e) => return db_error(e),
    };
    if rule.target_kind != "local" {
        return err(
            StatusCode::NOT_IMPLEMENTED,
            ErrorCode::NotImplemented,
            "remote sync targets are not implemented in this version",
        );
    }
    let (source, target) = match resolve_rule_paths(&state, &rule) {
        Ok(pair) => pair,
        Err(resp) => return resp,
    };
    let args = rsync_args(&source, &target, rule.delete_extra, true);
    let output = match tokio::task::spawn_blocking(move || run_rsync(&args)).await {
        Ok(output) => output,
        Err(e) => {
            tracing::warn!(error = %e, "sync dry-run task failed");
            return err(
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                "sync plan failed",
            );
        }
    };
    let itemize = match output {
        Ok(text) => parse_itemize(&text),
        Err(reason) => {
            return err(
                StatusCode::SERVICE_UNAVAILABLE,
                ErrorCode::Unsupported,
                reason,
            );
        }
    };
    let plan = StoredPlan::new(
        "sync",
        rule.id.clone(),
        vec![PlanStep {
            description: format!("rsync {} -> {}", rule.source, rule.destination),
            operation: "rsync".into(),
        }],
        if rule.delete_extra {
            "target-side extra files will be deleted"
        } else {
            "target-side extra files are kept"
        },
        rule_fingerprint(&rule),
        SystemTime::now(),
    );
    let plan = state.plans.lock().unwrap().create(plan);
    tracing::info!(
        user = %session.username,
        rule = %rule.id,
        plan = %plan.id,
        "audit: sync plan created"
    );
    Json(serde_json::json!({
        "plan_id": plan.id,
        "expires_at": plan.expires_at,
        "itemize": itemize,
    }))
    .into_response()
}

#[derive(Debug, Deserialize)]
pub(crate) struct ApplyBody {
    plan_id: String,
}

/// `POST /api/v1/storage/sync/{id}/apply` — consume a plan and run rsync as
/// a job. Without `--delete` unless the rule has `delete_extra` set.
pub(crate) async fn apply_rule(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<ApplyBody>,
) -> Response {
    let session = match authorize_csrf(&headers, &state, PERM_STORAGE_WRITE).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let rule = match state.db.sync_rule_by_id(&id).await {
        Ok(Some(rule)) => rule,
        Ok(None) => {
            return err(
                StatusCode::NOT_FOUND,
                ErrorCode::ServiceNotFound,
                format!("sync rule {id} not found"),
            );
        }
        Err(e) => return db_error(e),
    };
    let fingerprint = rule_fingerprint(&rule);
    let plan = state
        .plans
        .lock()
        .unwrap()
        .take(&body.plan_id, &fingerprint, SystemTime::now());
    match plan {
        Ok(_) => {}
        Err(nastra_core::PlanError::Stale | nastra_core::PlanError::Expired) => {
            return err(
                StatusCode::CONFLICT,
                ErrorCode::PlanStale,
                "plan expired or the rule changed",
            );
        }
        Err(nastra_core::PlanError::NotFound) => {
            return err(
                StatusCode::NOT_FOUND,
                ErrorCode::InvalidRequest,
                "plan not found",
            );
        }
    }
    let (source, target) = match resolve_rule_paths(&state, &rule) {
        Ok(pair) => pair,
        Err(resp) => return resp,
    };
    let job = match state.create_job("sync", &rule.id).await {
        Ok(job) => job,
        Err(e) => return db_error(e),
    };
    let body = serde_json::json!({ "job_id": job.id, "status": job.status });
    let spawn_state = state.clone();
    let job_id = job.id.clone();
    let rule_id = rule.id.clone();
    let delete_extra = rule.delete_extra;
    let args = rsync_args(&source, &target, delete_extra, false);
    tokio::spawn(async move {
        let _ = spawn_state
            .db
            .update_job(
                &job_id,
                JobStatus::Running,
                None,
                None,
                None,
                None,
                now_seconds(),
            )
            .await;
        let outcome = tokio::task::spawn_blocking(move || run_rsync(&args))
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
        match outcome {
            Ok(text) => {
                let summary: ItemizeSummary = parse_itemize(&text);
                let result = format!(
                    "ok: {} added, {} updated, {} deleted",
                    summary.add, summary.update, summary.delete
                );
                let _ = spawn_state
                    .db
                    .record_sync_result(&rule_id, true, now_seconds(), &result)
                    .await;
                let _ = spawn_state
                    .finish_job(&job_id, JobStatus::Succeeded, None)
                    .await;
            }
            Err(reason) => {
                let _ = spawn_state
                    .db
                    .record_sync_result(&rule_id, false, now_seconds(), &reason)
                    .await;
                let _ = spawn_state
                    .finish_job(&job_id, JobStatus::Failed, Some(reason))
                    .await;
            }
        }
    });
    tracing::info!(
        user = %session.username,
        rule = %id,
        job = %job.id,
        "audit: sync apply started"
    );
    (StatusCode::ACCEPTED, Json(body)).into_response()
}

/// Build the rsync argument list: never `--delete` unless explicitly asked,
/// always `--protect-args` and `--` before the paths (`docs/security.md`).
pub fn rsync_args(
    source: &std::path::Path,
    target: &std::path::Path,
    delete_extra: bool,
    dry_run: bool,
) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "-a".into(),
        "--protect-args".into(),
        "--itemize-changes".into(),
    ];
    if delete_extra {
        args.push("--delete".into());
    }
    if dry_run {
        args.push("--dry-run".into());
    }
    args.push("--".into());
    args.push(source.display().to_string());
    args.push(target.display().to_string());
    args
}

/// Run rsync synchronously; returns its stdout (itemize lines).
fn run_rsync(args: &[String]) -> Result<String, String> {
    let output = std::process::Command::new("rsync")
        .args(args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .map_err(|e| format!("rsync spawn failed: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "rsync exited with {}: {}",
            output.status,
            stderr.trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_ids_are_restricted_to_safe_characters() {
        assert!(valid_rule_id("backup-docs"));
        assert!(valid_rule_id("docs_1"));
        assert!(!valid_rule_id(""));
        assert!(!valid_rule_id("Backup"));
        assert!(!valid_rule_id("../etc"));
        assert!(!valid_rule_id("a b"));
    }

    #[test]
    fn remote_and_unknown_targets_are_rejected() {
        let remote = SyncTarget {
            kind: "remote".into(),
            path: Some("/srv".into()),
            host: Some("nas.local".into()),
        };
        let err = target_fields(&remote).unwrap_err();
        assert_eq!(err.status(), StatusCode::NOT_IMPLEMENTED);
        let local_missing = SyncTarget {
            kind: "local".into(),
            path: None,
            host: None,
        };
        assert_eq!(
            target_fields(&local_missing).unwrap_err().status(),
            StatusCode::BAD_REQUEST
        );
        let local = SyncTarget {
            kind: "local".into(),
            path: Some("data/docs".into()),
            host: None,
        };
        assert_eq!(
            target_fields(&local).unwrap(),
            ("local".into(), "data/docs".into())
        );
    }

    #[test]
    fn source_paths_must_be_root_relative() {
        assert!(check_source_path("docs/notes").is_ok());
        assert!(check_source_path("../etc").is_err());
        assert!(check_source_path("/abs/path").is_err());
        assert!(check_source_path("  ").is_err());
    }

    #[test]
    fn rsync_args_never_delete_by_default() {
        let src = PathBuf::from("/srv/docs");
        let dst = PathBuf::from("/srv/backup");
        let args = rsync_args(&src, &dst, false, true);
        assert!(!args.contains(&"--delete".to_string()));
        assert!(args.contains(&"--dry-run".to_string()));
        assert!(args.contains(&"--protect-args".to_string()));
        let sep = args.iter().position(|a| a == "--").unwrap();
        assert_eq!(args[sep + 1], "/srv/docs");
        assert_eq!(args[sep + 2], "/srv/backup");

        let args = rsync_args(&src, &dst, true, false);
        assert!(args.contains(&"--delete".to_string()));
        assert!(!args.contains(&"--dry-run".to_string()));
    }

    #[test]
    fn rule_view_maps_local_and_remote_targets() {
        let rule = SyncRule {
            id: "backup-docs".into(),
            name: Some("文档备份".into()),
            source: "docs/".into(),
            destination: "data/docs".into(),
            target_kind: "local".into(),
            delete_extra: false,
            enabled: true,
            last_success_at: Some(100),
            last_result: Some("ok".into()),
            created_at: 50,
        };
        let view = SyncRuleView::from(rule.clone());
        let value = serde_json::to_value(&view).unwrap();
        assert_eq!(value["name"], "文档备份");
        assert_eq!(value["target"]["kind"], "local");
        assert_eq!(value["target"]["path"], "data/docs");
        assert_eq!(value["delete_extra"], false);
        assert_eq!(value["last_run_at"], 100);

        let remote = SyncRule {
            target_kind: "remote".into(),
            destination: "nas.local".into(),
            ..rule
        };
        let value = serde_json::to_value(SyncRuleView::from(remote)).unwrap();
        assert_eq!(value["target"]["kind"], "remote");
        assert_eq!(value["target"]["host"], "nas.local");
        assert!(value["target"].get("path").is_none());
    }

    #[test]
    fn fingerprint_changes_when_the_rule_changes() {
        let rule = SyncRule {
            id: "r".into(),
            name: None,
            source: "docs".into(),
            destination: "data/docs".into(),
            target_kind: "local".into(),
            delete_extra: false,
            enabled: true,
            last_success_at: None,
            last_result: None,
            created_at: 0,
        };
        let base = rule_fingerprint(&rule);
        let changed = SyncRule {
            delete_extra: true,
            ..rule.clone()
        };
        assert_ne!(base, rule_fingerprint(&changed));
        assert_eq!(base, rule_fingerprint(&rule.clone()));
    }
}
