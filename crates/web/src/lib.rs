//! `nastra-web` HTTP API surface.
//!
//! All responses under `/api/v1` share the same snake_case wire convention and
//! the `{code, message, request_id}` error body from `docs/api.md`.

pub mod auth;
pub mod config;
pub mod files;
pub mod modules_proxy;
pub mod router;
pub mod state;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response, Sse};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use nastra_core::StoredPlan;
use nastra_core::db::{DbError, NewUser, Role};
use nastra_protocol::{
    ApiError, ErrorCode, Event, JobStatus, LocalizedName, LogEntry, LogQuery, ModuleState,
    ModuleSummary, Plan, PlanStep,
};
use serde::{Deserialize, Serialize};
use state::{AppState, CSRF_COOKIE, SESSION_COOKIE, SESSION_TTL};
use std::time::SystemTime;
use tokio_stream::StreamExt;
use tokio_stream::wrappers::BroadcastStream;
use tracing::{info, warn};

/// Body of `PATCH /api/v1/modules/{id}`.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ModulePatch {
    pub enabled: bool,
}

/// Body of `POST /api/v1/auth/login`.
#[derive(Debug, Clone, Deserialize)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
    /// Optional init code (first boot).
    #[serde(default)]
    pub init_code: Option<String>,
}

pub fn err(status: StatusCode, code: ErrorCode, message: impl Into<String>) -> Response {
    (status, Json(ApiError::new(code, message))).into_response()
}

async fn session_from_headers(headers: &HeaderMap, state: &AppState) -> Option<state::Session> {
    // Device tokens (CLI and standalone clients) take the Bearer path first;
    // browsers never send an Authorization header.
    if headers.get(header::AUTHORIZATION).is_some()
        && let Some(session) = router::auth_tokens::bearer_session(headers, state).await
    {
        return Some(session);
    }
    let cookie = headers.get(header::COOKIE)?.to_str().ok()?;
    for part in cookie.split(';') {
        let part = part.trim();
        if let Some(value) = part.strip_prefix(&format!("{SESSION_COOKIE}=")) {
            return state.session(value).await.ok().flatten();
        }
    }
    None
}

async fn require_auth(headers: &HeaderMap, state: &AppState) -> Result<state::Session, Response> {
    session_from_headers(headers, state).await.ok_or_else(|| {
        err(
            StatusCode::UNAUTHORIZED,
            ErrorCode::Unauthorized,
            "login required",
        )
    })
}

fn db_error(error: DbError) -> Response {
    tracing::error!(%error, "database error");
    err(
        StatusCode::INTERNAL_SERVER_ERROR,
        ErrorCode::Internal,
        "internal storage error",
    )
}

/// Write operations verify the CSRF header against the session token.
pub async fn require_csrf(
    headers: &HeaderMap,
    state: &AppState,
) -> Result<state::Session, Response> {
    let session = require_auth(headers, state).await?;
    let supplied = headers
        .get("x-nastra-csrf")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if supplied != session.csrf_token {
        return Err(err(
            StatusCode::FORBIDDEN,
            ErrorCode::Forbidden,
            "invalid CSRF token",
        ));
    }
    Ok(session)
}

fn client_key(headers: &HeaderMap) -> String {
    headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("local")
        .to_string()
}

fn cookie_pair(name: &str, value: &str, max_age: i64) -> String {
    format!("{name}={value}; HttpOnly; SameSite=Strict; Path=/; Max-Age={max_age}")
}

fn csrf_cookie(value: &str) -> String {
    format!("{CSRF_COOKIE}={value}; SameSite=Strict; Path=/; Max-Age=86400")
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/api/v1/auth/login", post(login))
        .route("/api/v1/auth/logout", post(logout))
        .route("/api/v1/system", get(system))
        .route("/api/v1/modules", get(modules))
        .route("/api/v1/modules/{id}", patch(patch_module))
        .route("/api/v1/modules/{id}/services", get(module_services))
        .route("/api/v1/modules/{id}/units", get(module_units))
        .route("/api/v1/modules/services/units", get(service_units))
        .route(
            "/api/v1/modules/services/units/{name}",
            get(service_unit_detail),
        )
        .route(
            "/api/v1/modules/{id}/units/{name}/{action}",
            post(unit_action),
        )
        .route("/api/v1/modules/files/copy", post(files::files_copy))
        .route("/api/v1/modules/files/move", post(files::files_move))
        .route("/api/v1/modules/logs/entries", get(log_entries))
        .route("/api/v1/modules/logs/stream", get(log_stream))
        .route("/api/v1/plans/apply", post(apply_plan_direct))
        .route("/api/v1/plans/{plan_id}/apply", post(apply_plan))
        .route("/api/v1/jobs/{id}", get(job_status))
        .route("/api/v1/events", get(events_stream))
        .merge(router::routes())
        .fallback(static_files)
        .with_state(state)
}

/// Serve the built web desktop from `/usr/share/nastra/web` (docs/setup.md
/// layout). Requests outside the directory (or without an installed desktop)
/// fall through to 404; API routes are matched before this fallback.
async fn static_files(uri: axum::http::Uri) -> Response {
    let root = std::env::var_os("NASTRA_WEB_DIST")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("/usr/share/nastra/web"));
    // Percent-decode first: `%2e%2e` must be treated exactly like `..`.
    let path = percent_decode(uri.path().trim_start_matches('/'));
    let target: String = if path.is_empty() {
        "index.html".into()
    } else {
        path
    };
    // Reject any `..` component before joining: Path::starts_with is purely
    // lexical and `root.join("..")` would pass it while pointing outside.
    if target.split('/').any(|seg| seg == "..") {
        return err(StatusCode::NOT_FOUND, ErrorCode::FileNotFound, "not found");
    }
    let candidate = root.join(&target);
    // Refuse traversal: the final path must stay under the web root.
    if !candidate.starts_with(&root) {
        return err(StatusCode::NOT_FOUND, ErrorCode::FileNotFound, "not found");
    }
    match tokio::fs::read(&candidate).await {
        Ok(bytes) => {
            let mime = mime_type(&target);
            (StatusCode::OK, [(header::CONTENT_TYPE, mime)], bytes).into_response()
        }
        Err(_) => {
            // SPA routing: unknown paths fall back to the shell.
            match tokio::fs::read(root.join("index.html")).await {
                Ok(bytes) => (
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                    bytes,
                )
                    .into_response(),
                Err(_) => err(
                    StatusCode::NOT_FOUND,
                    ErrorCode::FileNotFound,
                    "web desktop not installed",
                ),
            }
        }
    }
}

/// Decode `%xx` escapes and `+`; invalid escapes pass through unchanged so a
/// malformed URL still lands on the SPA fallback instead of erroring.
fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() + 1
                && i + 2 <= bytes.len() - 1 + 1
                && i + 2 < bytes.len() + 1 =>
            {
                if i + 2 < bytes.len()
                    && let Ok(hi) = u8::from_str_radix(&(bytes[i + 1] as char).to_string(), 16)
                    && let Ok(lo) = u8::from_str_radix(&(bytes[i + 2] as char).to_string(), 16)
                {
                    out.push(hi * 16 + lo);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Minimal extension → Content-Type mapping (no full mime crate for eight
/// extensions the build produces).
fn mime_type(path: &str) -> &'static str {
    match path.rsplit('.').next() {
        Some("html") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js") | Some("mjs") => "text/javascript; charset=utf-8",
        Some("json") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("map") => "application/json",
        _ => "application/octet-stream",
    }
}

async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<LoginRequest>,
) -> Response {
    let key = client_key(&headers);
    if !state.login_limiter.check(&key, SystemTime::now()) {
        warn!(user = %body.username, client = %key, "audit: login failed (rate limited)");
        return err(
            StatusCode::TOO_MANY_REQUESTS,
            ErrorCode::RateLimited,
            "too many login attempts",
        );
    }
    // First-boot initialization flow: create the admin account once.
    match state.db.user_by_name("admin").await {
        Err(e) => return db_error(e),
        Ok(None) => match &body.init_code {
            Some(code)
                if code == &state.current_init_code()
                    && !code.is_empty()
                    && !body.password.is_empty() =>
            {
                let password_hash = match nastra_core::hash_password(&body.password) {
                    Ok(hash) => hash,
                    Err(e) => {
                        return err(
                            StatusCode::BAD_REQUEST,
                            ErrorCode::InvalidRequest,
                            e.to_string(),
                        );
                    }
                };
                let new_user = NewUser {
                    username: "admin".into(),
                    password_hash,
                    role: Role::Admin,
                    linux_user: None,
                    linux_uid: None,
                };
                if let Err(e) = state.db.create_user(&new_user).await {
                    return db_error(e);
                }
                // The init code is single-use: drop it once the admin
                // account exists (docs/security.md).
                if let Err(e) = state.db.delete_setting("init_code").await {
                    return db_error(e);
                }
                state.init_code.write().unwrap().clear();
                state.login_limiter.reset(&key);
            }
            _ => {
                warn!(user = %body.username, "audit: login failed (invalid init code)");
                return err(
                    StatusCode::UNAUTHORIZED,
                    ErrorCode::Unauthorized,
                    "invalid credentials",
                );
            }
        },
        Ok(Some(_)) => {}
    }
    let user = match state.db.user_by_name(&body.username).await {
        Ok(Some(user)) => user,
        Ok(None) => {
            warn!(user = %body.username, client = %key, "audit: login failed (invalid credentials)");
            return err(
                StatusCode::UNAUTHORIZED,
                ErrorCode::Unauthorized,
                "invalid credentials",
            );
        }
        Err(e) => return db_error(e),
    };
    match nastra_core::verify_password(&body.password, &user.password_hash) {
        Ok(()) => {
            info!(user = %user.username, "audit: login succeeded");
            state.login_limiter.reset(&key);
            let (session_id, session) = match state.create_session(&user.username).await {
                Ok(pair) => pair,
                Err(e) => return db_error(e),
            };
            let body = serde_json::json!({ "username": user.username });
            let mut response = Json(body).into_response();
            let max_age = SESSION_TTL.as_secs() as i64;
            response.headers_mut().append(
                header::SET_COOKIE,
                cookie_pair(SESSION_COOKIE, &session_id, max_age)
                    .parse()
                    .unwrap(),
            );
            response.headers_mut().append(
                header::SET_COOKIE,
                csrf_cookie(&session.csrf_token).parse().unwrap(),
            );
            response
        }
        Err(_) => {
            warn!(user = %body.username, client = %key, "audit: login failed (invalid credentials)");
            err(
                StatusCode::UNAUTHORIZED,
                ErrorCode::Unauthorized,
                "invalid credentials",
            )
        }
    }
}

async fn logout(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(cookie) = headers.get(header::COOKIE).and_then(|v| v.to_str().ok()) {
        for part in cookie.split(';') {
            if let Some(value) = part.trim().strip_prefix(&format!("{SESSION_COOKIE}="))
                && let Err(e) = state.destroy_session(value).await
            {
                tracing::warn!(%e, "failed to delete session");
            }
        }
    }
    let mut response = Json(serde_json::json!({ "ok": true })).into_response();
    response.headers_mut().append(
        header::SET_COOKIE,
        cookie_pair(SESSION_COOKIE, "", 0).parse().unwrap(),
    );
    response
        .headers_mut()
        .append(header::SET_COOKIE, csrf_cookie("").parse().unwrap());
    response
}

async fn system(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_auth(&headers, &state).await {
        return resp;
    }
    Json(state.system_info()).into_response()
}

async fn modules(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_auth(&headers, &state).await {
        return resp;
    }
    let mut list: Vec<ModuleSummary> = state.modules.read().unwrap().values().cloned().collect();
    list.sort_by(|a, b| a.id.cmp(&b.id));
    Json(list).into_response()
}

async fn patch_module(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<ModulePatch>,
) -> Response {
    let session = match require_csrf(&headers, &state).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let Some(module) = state.modules.read().unwrap().get(&id).cloned() else {
        return err(
            StatusCode::NOT_FOUND,
            ErrorCode::ServiceNotFound,
            format!("module {id} not found"),
        );
    };
    if module.state == ModuleState::Unavailable {
        if body.enabled {
            return err(
                StatusCode::CONFLICT,
                ErrorCode::ModuleUnavailable,
                module
                    .reason
                    .clone()
                    .unwrap_or_else(|| format!("module {id} is unavailable")),
            );
        }
        // A module whose conditions are not met stays unavailable; there is
        // nothing to disable.
        return Json(module).into_response();
    }
    // Persist the user's intent before reflecting it in memory.
    if let Err(e) = state.db.set_module_enabled(&id, body.enabled).await {
        return db_error(e);
    }
    let new_state = if body.enabled {
        ModuleState::Active
    } else {
        ModuleState::Disabled
    };
    let summary = {
        let mut modules = state.modules.write().unwrap();
        let Some(module) = modules.get_mut(&id) else {
            return err(
                StatusCode::NOT_FOUND,
                ErrorCode::ServiceNotFound,
                format!("module {id} not found"),
            );
        };
        module.state = new_state;
        module.clone()
    };
    info!(
        user = %session.username,
        module = %id,
        enabled = body.enabled,
        "audit: module toggled"
    );
    state.emit_event(Event::ModuleChanged {
        id: id.clone(),
        state: summary.state,
    });
    Json(summary).into_response()
}

fn check_module_enabled(state: &AppState, id: &str) -> Result<(), Response> {
    let modules = state.modules.read().unwrap();
    match modules.get(id) {
        None => Err(err(
            StatusCode::NOT_FOUND,
            ErrorCode::ServiceNotFound,
            format!("module {id} not found"),
        )),
        Some(m) if m.state == ModuleState::Disabled || m.state == ModuleState::Unavailable => {
            Err(err(
                StatusCode::FORBIDDEN,
                ErrorCode::ModuleDisabled,
                format!("module {id} is disabled or unavailable"),
            ))
        }
        Some(_) => Ok(()),
    }
}

async fn module_services(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_auth(&headers, &state).await {
        return resp;
    }
    if let Err(resp) = check_module_enabled(&state, &id) {
        return resp;
    }
    let units = state.systemd.list_units(&state.units).await;
    Json(units).into_response()
}

async fn module_units(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    module_services(State(state), headers, Path(id)).await
}

async fn service_units(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_auth(&headers, &state).await {
        return resp;
    }
    if let Err(resp) = check_module_enabled(&state, "services") {
        return resp;
    }
    let units = state.systemd.list_units(&state.units).await;
    Json(units).into_response()
}

async fn service_unit_detail(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    if let Err(resp) = require_auth(&headers, &state).await {
        return resp;
    }
    if let Err(resp) = check_module_enabled(&state, "services") {
        return resp;
    }
    match state.systemd.get_unit(&state.units, &name).await {
        Ok(unit) => Json(unit).into_response(),
        Err(_) => err(
            StatusCode::NOT_FOUND,
            ErrorCode::ServiceNotFound,
            format!("service {name} not found"),
        ),
    }
}

fn is_valid_action(action: &str) -> bool {
    matches!(action, "start" | "stop" | "restart" | "enable" | "disable")
}

async fn unit_action(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, name, action)): Path<(String, String, String)>,
) -> Response {
    if let Err(resp) = require_csrf(&headers, &state).await {
        return resp;
    }
    if let Err(resp) = check_module_enabled(&state, &id) {
        return resp;
    }
    if id != "services" {
        return err(
            StatusCode::NOT_FOUND,
            ErrorCode::ServiceNotFound,
            format!("module {id} has no unit actions"),
        );
    }
    if !is_valid_action(&action) {
        return err(
            StatusCode::BAD_REQUEST,
            ErrorCode::InvalidRequest,
            format!("invalid unit action: {action}"),
        );
    }
    // Refuse unknown units up front so the caller gets a 404 instead of a
    // job that can only fail.
    match state.systemd.get_unit(&state.units, &name).await {
        Ok(_) => {}
        Err(_) => {
            return err(
                StatusCode::NOT_FOUND,
                ErrorCode::ServiceNotFound,
                format!("service {name} not found"),
            );
        }
    }
    let Some(op) = router::services::parse_action(&action) else {
        return err(
            StatusCode::BAD_REQUEST,
            ErrorCode::InvalidRequest,
            format!("invalid unit action: {action}"),
        );
    };
    let job = match state.create_job(&action, &name).await {
        Ok(job) => job,
        Err(e) => return db_error(e),
    };
    state.emit_log(LogEntry {
        timestamp: job.created_at,
        unit: name.clone(),
        priority: 6,
        message: format!("queued {action} via nastra-web"),
        cursor: format!("job={}", job.id),
    });
    let body = serde_json::json!({ "job_id": job.id, "status": job.status });
    let outcome = state.systemd.apply(&state.units, op, &name).await;
    match outcome {
        Ok(()) => {
            if let Err(e) = state.finish_job(&job.id, JobStatus::Succeeded, None).await {
                return db_error(e);
            }
            let changed = match state.systemd.get_unit(&state.units, &name).await {
                Ok(refreshed) => Event::UnitChanged {
                    name: name.clone(),
                    active_state: refreshed.active_state,
                    sub_state: refreshed.sub_state,
                },
                Err(_) => Event::UnitChanged {
                    name: name.clone(),
                    active_state: "active".into(),
                    sub_state: "running".into(),
                },
            };
            state.emit_event(changed);
        }
        Err(e) => {
            if let Err(db) = state
                .finish_job(&job.id, JobStatus::Failed, Some(e.to_string()))
                .await
            {
                return db_error(db);
            }
        }
    }
    (StatusCode::ACCEPTED, Json(body)).into_response()
}

async fn log_entries(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<LogQuery>,
) -> Response {
    if let Err(resp) = require_auth(&headers, &state).await {
        return resp;
    }
    if let Err(resp) = check_module_enabled(&state, "logs") {
        return resp;
    }
    let entries = state.query_logs(&query).await;
    // Only emit the last 5000 lines to the browser (docs/web.md).
    let start = entries.len().saturating_sub(5000);
    Json(entries[start..].to_vec()).into_response()
}

async fn log_stream(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_auth(&headers, &state).await {
        return resp;
    }
    if let Err(resp) = check_module_enabled(&state, "logs") {
        return resp;
    }
    state.ensure_journal_follow().await;
    let rx = state.log_events.subscribe();
    let stream = BroadcastStream::new(rx).filter_map(|item| match item {
        Ok(Event::LogEntry { entry }) => Some(Ok::<_, std::convert::Infallible>(
            axum::response::sse::Event::default()
                .event("log")
                .json_data(entry)
                .unwrap_or_default(),
        )),
        _ => None,
    });
    Sse::new(stream).into_response()
}

async fn job_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_auth(&headers, &state).await {
        return resp;
    }
    match state.job(&id).await {
        Ok(Some(job)) => Json(job).into_response(),
        Ok(None) => err(
            StatusCode::NOT_FOUND,
            ErrorCode::ServiceNotFound,
            format!("job {id} not found"),
        ),
        Err(e) => db_error(e),
    }
}

async fn events_stream(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_auth(&headers, &state).await {
        return resp;
    }
    let rx = state.events.subscribe();
    let stream = BroadcastStream::new(rx).filter_map(|item| match item {
        Ok(event) => Some(Ok::<_, std::convert::Infallible>(
            axum::response::sse::Event::default()
                .event("event")
                .json_data(event)
                .unwrap_or_default(),
        )),
        _ => None,
    });
    Sse::new(stream).into_response()
}

/// Skeleton plan endpoint for dangerous operations. v0.1 has no dangerous
/// operations, so this always returns `PLAN_REQUIRED` / `PLAN_STALE` to keep
/// the two-step contract testable.
async fn apply_plan_direct(State(_state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_csrf(&headers, &_state).await {
        return resp;
    }
    err(
        StatusCode::CONFLICT,
        ErrorCode::PlanRequired,
        "dangerous operations require a plan",
    )
}

async fn apply_plan(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(plan_id): Path<String>,
) -> Response {
    if let Err(resp) = require_csrf(&headers, &state).await {
        return resp;
    }
    let now = SystemTime::now();
    let result = state.plans.lock().unwrap().take(&plan_id, "current", now);
    match result {
        Ok(plan) => {
            let job = match state.create_job(plan.action, plan.target).await {
                Ok(job) => job,
                Err(e) => return db_error(e),
            };
            let body = serde_json::json!({ "job_id": job.id, "status": job.status });
            if let Err(e) = state.finish_job(&job.id, JobStatus::Succeeded, None).await {
                return db_error(e);
            }
            (StatusCode::ACCEPTED, Json(body)).into_response()
        }
        Err(nastra_core::PlanError::Stale) => err(
            StatusCode::CONFLICT,
            ErrorCode::PlanStale,
            "plan expired or resource fingerprint changed",
        ),
        Err(nastra_core::PlanError::NotFound) => err(
            StatusCode::NOT_FOUND,
            ErrorCode::InvalidRequest,
            "plan not found",
        ),
        Err(nastra_core::PlanError::Expired) => {
            err(StatusCode::CONFLICT, ErrorCode::PlanStale, "plan expired")
        }
    }
}

/// Helper used by tests and future plan-creating endpoints.
pub fn register_plan(state: &AppState, action: &str, target: &str, fingerprint: &str) -> Plan {
    let stored = StoredPlan::new(
        action,
        target,
        vec![PlanStep {
            description: "confirm affected resource".into(),
            operation: "verify".into(),
        }],
        "this operation changes system state",
        fingerprint,
        SystemTime::now(),
    );
    state.plans.lock().unwrap().create(stored)
}

/// Localized name re-export for external API consumers.
pub type ApiLocalizedName = LocalizedName;

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    struct TestApp {
        app: Router,
        state: AppState,
        _dir: tempfile::TempDir,
    }

    /// Build a web app on a fresh temporary database file.
    async fn app() -> TestApp {
        let dir = tempfile::tempdir().unwrap();
        let db = nastra_core::db::Db::open(dir.path().join("nastra.db"))
            .await
            .unwrap();
        db.migrate().await.unwrap();
        let state = AppState::open(db).await.unwrap();
        TestApp {
            app: router(state.clone()),
            state,
            _dir: dir,
        }
    }

    async fn send(app: &Router, req: Request<Body>) -> Response {
        app.clone().oneshot(req).await.unwrap()
    }

    async fn login(app: &Router, state: &AppState) -> (String, String) {
        let body = serde_json::json!({
            "username": "admin",
            "password": "test-password",
            "init_code": state.current_init_code()
        });
        let resp = send(
            app,
            Request::builder()
                .method("POST")
                .uri("/api/v1/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .header("x-forwarded-for", "127.0.0.1")
                .body(Body::from(serde_json::to_vec(&body).unwrap()))
                .unwrap(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let cookies: Vec<String> = resp
            .headers()
            .get_all(header::SET_COOKIE)
            .iter()
            .flat_map(|v| v.to_str().unwrap().split(", "))
            .map(str::to_string)
            .collect();
        let session = cookies
            .iter()
            .find(|c| c.starts_with(&format!("{SESSION_COOKIE}=")))
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .trim_start_matches(&format!("{SESSION_COOKIE}="))
            .to_string();
        let csrf = cookies
            .iter()
            .find(|c| c.starts_with(&format!("{CSRF_COOKIE}=")))
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .trim_start_matches(&format!("{CSRF_COOKIE}="))
            .to_string();
        (session, csrf)
    }

    fn auth_headers(session: &str, csrf: &str) -> Vec<(&'static str, String)> {
        vec![
            (
                header::COOKIE.as_str(),
                format!("{SESSION_COOKIE}={session}"),
            ),
            ("x-nastra-csrf", csrf.to_string()),
        ]
    }

    #[tokio::test]
    async fn unauthenticated_request_returns_exact_error_shape() {
        let t = app().await;
        let resp = send(
            &t.app,
            Request::builder()
                .uri("/api/v1/system")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["code"], "UNAUTHORIZED");
        assert!(json["message"].is_string());
        assert!(json["request_id"].as_str().unwrap().len() > 10);
        assert_eq!(json.as_object().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn login_flow_and_system_info_shape() {
        let t = app().await;
        let (session, csrf) = login(&t.app, &t.state).await;

        let mut req = Request::builder().uri("/api/v1/system");
        for (k, v) in auth_headers(&session, &csrf) {
            req = req.header(k, v);
        }
        let resp = send(&t.app, req.body(Body::empty()).unwrap()).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        for key in ["hostname", "distro", "kernel", "uptime_seconds"] {
            assert!(json.get(key).is_some(), "missing {key}");
        }

        // Logout invalidates the session.
        let mut req = Request::builder().method("POST").uri("/api/v1/auth/logout");
        for (k, v) in auth_headers(&session, &csrf) {
            req = req.header(k, v);
        }
        let resp = send(&t.app, req.body(Body::empty()).unwrap()).await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(t.state.session(&session).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn log_entries_accepts_queries_without_kernel() {
        let t = app().await;
        let (session, csrf) = login(&t.app, &t.state).await;

        // Regression: `kernel` used to be a required query field, so a plain
        // `?unit=...` request failed deserialization (400). Found while
        // debugging the release build on the Debian 13 target.
        let mut req = Request::builder().uri("/api/v1/modules/logs/entries?unit=ssh.service");
        for (k, v) in auth_headers(&session, &csrf) {
            req = req.header(k, v);
        }
        let resp = send(&t.app, req.body(Body::empty()).unwrap()).await;
        assert_eq!(resp.status(), StatusCode::OK);

        // The kernel filter still works when provided.
        let mut req = Request::builder().uri("/api/v1/modules/logs/entries?kernel=true");
        for (k, v) in auth_headers(&session, &csrf) {
            req = req.header(k, v);
        }
        let resp = send(&t.app, req.body(Body::empty()).unwrap()).await;
        assert_eq!(resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn module_list_and_patch_csrf() {
        let t = app().await;
        let (session, csrf) = login(&t.app, &t.state).await;

        let mut req = Request::builder().uri("/api/v1/modules");
        for (k, v) in auth_headers(&session, &csrf) {
            req = req.header(k, v);
        }
        let resp = send(&t.app, req.body(Body::empty()).unwrap()).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let modules: Vec<ModuleSummary> = serde_json::from_slice(&body).unwrap();
        assert_eq!(modules.len(), 4);
        assert!(
            modules
                .iter()
                .any(|m| m.id == "services" && m.state == ModuleState::Active)
        );

        // Missing CSRF header is forbidden.
        let patch = serde_json::to_vec(&ModulePatch { enabled: false }).unwrap();
        let resp = send(
            &t.app,
            Request::builder()
                .method("PATCH")
                .uri("/api/v1/modules/services")
                .header(header::COOKIE, format!("{SESSION_COOKIE}={session}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(patch.clone()))
                .unwrap(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        // With CSRF header, disabled module returns MODULE_DISABLED.
        let mut req = Request::builder()
            .method("PATCH")
            .uri("/api/v1/modules/services")
            .header(header::CONTENT_TYPE, "application/json");
        for (k, v) in auth_headers(&session, &csrf) {
            req = req.header(k, v);
        }
        let resp = send(&t.app, req.body(Body::from(patch)).unwrap()).await;
        assert_eq!(resp.status(), StatusCode::OK);

        let mut req = Request::builder().uri("/api/v1/modules/services/units");
        for (k, v) in auth_headers(&session, &csrf) {
            req = req.header(k, v);
        }
        let resp = send(&t.app, req.body(Body::empty()).unwrap()).await;
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["code"], "MODULE_DISABLED");
    }

    #[tokio::test]
    async fn unit_action_returns_202_job_and_service_not_found() {
        let t = app().await;
        let (session, csrf) = login(&t.app, &t.state).await;

        let mut req = Request::builder()
            .method("POST")
            .uri("/api/v1/modules/services/units/ssh.service/restart");
        for (k, v) in auth_headers(&session, &csrf) {
            req = req.header(k, v);
        }
        let resp = send(&t.app, req.body(Body::empty()).unwrap()).await;
        assert_eq!(resp.status(), StatusCode::ACCEPTED);
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let job_id = json["job_id"].as_str().unwrap();
        assert_eq!(json["status"], "queued");

        let mut req = Request::builder().uri(format!("/api/v1/jobs/{job_id}"));
        for (k, v) in auth_headers(&session, &csrf) {
            req = req.header(k, v);
        }
        let resp = send(&t.app, req.body(Body::empty()).unwrap()).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let job: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(job["status"], "succeeded");

        let mut req = Request::builder()
            .method("POST")
            .uri("/api/v1/modules/services/units/missing.service/restart");
        for (k, v) in auth_headers(&session, &csrf) {
            req = req.header(k, v);
        }
        let resp = send(&t.app, req.body(Body::empty()).unwrap()).await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["code"], "SERVICE_NOT_FOUND");
    }

    #[tokio::test]
    async fn plan_apply_contract() {
        let t = app().await;
        let (session, csrf) = login(&t.app, &t.state).await;

        let mut req = Request::builder().method("POST").uri("/api/v1/plans/apply");
        for (k, v) in auth_headers(&session, &csrf) {
            req = req.header(k, v);
        }
        let resp = send(&t.app, req.body(Body::empty()).unwrap()).await;
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&body).unwrap()["code"],
            "PLAN_REQUIRED"
        );

        let plan = register_plan(&t.state, "format", "/dev/disk/by-id/test", "current");
        let mut req = Request::builder()
            .method("POST")
            .uri(format!("/api/v1/plans/{}/apply", plan.id));
        for (k, v) in auth_headers(&session, &csrf) {
            req = req.header(k, v);
        }
        let resp = send(&t.app, req.body(Body::empty()).unwrap()).await;
        assert_eq!(resp.status(), StatusCode::ACCEPTED);
    }

    #[tokio::test]
    async fn enabling_unavailable_module_returns_module_unavailable() {
        let t = app().await;
        let (session, csrf) = login(&t.app, &t.state).await;

        let patch = serde_json::to_vec(&ModulePatch { enabled: true }).unwrap();
        let mut req = Request::builder()
            .method("PATCH")
            .uri("/api/v1/modules/files")
            .header(header::CONTENT_TYPE, "application/json");
        for (k, v) in auth_headers(&session, &csrf) {
            req = req.header(k, v);
        }
        let resp = send(&t.app, req.body(Body::from(patch)).unwrap()).await;
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["code"], "MODULE_UNAVAILABLE");
        assert_eq!(
            t.state.modules.read().unwrap().get("files").unwrap().state,
            ModuleState::Unavailable
        );

        // Disabling an unavailable module leaves it unavailable.
        let patch = serde_json::to_vec(&ModulePatch { enabled: false }).unwrap();
        let mut req = Request::builder()
            .method("PATCH")
            .uri("/api/v1/modules/files")
            .header(header::CONTENT_TYPE, "application/json");
        for (k, v) in auth_headers(&session, &csrf) {
            req = req.header(k, v);
        }
        let resp = send(&t.app, req.body(Body::from(patch)).unwrap()).await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            t.state.modules.read().unwrap().get("files").unwrap().state,
            ModuleState::Unavailable
        );
    }

    #[tokio::test]
    async fn state_survives_restart_through_database() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nastra.db");

        let (job_id, session, csrf) = {
            let db = nastra_core::db::Db::open(&path).await.unwrap();
            db.migrate().await.unwrap();
            let state = AppState::open(db).await.unwrap();
            let app = router(state.clone());
            let (session, csrf) = login(&app, &state).await;

            // A unit action records a job.
            let mut req = Request::builder()
                .method("POST")
                .uri("/api/v1/modules/services/units/ssh.service/restart");
            for (k, v) in auth_headers(&session, &csrf) {
                req = req.header(k, v);
            }
            let resp = send(&app, req.body(Body::empty()).unwrap()).await;
            assert_eq!(resp.status(), StatusCode::ACCEPTED);
            let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
                .await
                .unwrap();
            let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
            let job_id = json["job_id"].as_str().unwrap().to_string();

            // Disable the services module.
            let patch = serde_json::to_vec(&ModulePatch { enabled: false }).unwrap();
            let mut req = Request::builder()
                .method("PATCH")
                .uri("/api/v1/modules/services")
                .header(header::CONTENT_TYPE, "application/json");
            for (k, v) in auth_headers(&session, &csrf) {
                req = req.header(k, v);
            }
            let resp = send(&app, req.body(Body::from(patch)).unwrap()).await;
            assert_eq!(resp.status(), StatusCode::OK);
            (job_id, session, csrf)
        };

        // "Restart": reopen the same database file with fresh state.
        let db = nastra_core::db::Db::open(&path).await.unwrap();
        let state = AppState::open(db).await.unwrap();
        let app = router(state.clone());

        // Module intent was persisted.
        assert_eq!(
            state.modules.read().unwrap().get("services").unwrap().state,
            ModuleState::Disabled
        );

        // The session is still valid and the job history is still queryable.
        let mut req = Request::builder().uri(format!("/api/v1/jobs/{job_id}"));
        for (k, v) in auth_headers(&session, &csrf) {
            req = req.header(k, v);
        }
        let resp = send(&app, req.body(Body::empty()).unwrap()).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let job: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(job["status"], "succeeded");
    }
}
