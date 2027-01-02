//! RBAC routes (`docs/api.md`, 「权限与角色（RBAC，v0.2）」 and `docs/access.md`).
//!
//! Role CRUD, the permission catalog, user role bindings, effective
//! permissions and the append-only permission audit. Everything except
//! `GET /api/v1/permissions`, self-checks and self effective-permissions
//! requires `users.manage`; denial answers `403` + `FORBIDDEN` with
//! `details.required` naming the missing permission. Role and binding
//! changes are written to the permission audit table and traced.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use nastra_core::db::roles::{AuditFilter, PermissionAuditRecord, RoleRecord};
use nastra_protocol::{ApiError, ErrorCode};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::router::{db_error, now_seconds};
use crate::state::{AppState, Session};
use crate::{err, require_auth, require_csrf};

pub const PERM_USERS_MANAGE: &str = "users.manage";

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/roles", get(list_roles).post(create_role))
        .route(
            "/api/v1/roles/{id}",
            get(get_role).patch(update_role).delete(delete_role),
        )
        .route("/api/v1/permissions", get(list_permissions))
        .route("/api/v1/permissions/check", post(check_permissions))
        .route(
            "/api/v1/users/{id}/roles",
            get(list_user_roles).post(replace_user_roles),
        )
        .route(
            "/api/v1/users/{id}/roles/{role_id}",
            axum::routing::delete(revoke_user_role),
        )
        .route(
            "/api/v1/users/{id}/effective-permissions",
            get(effective_permissions),
        )
        .route("/api/v1/audit/permissions", get(audit_permissions))
        .route("/api/v1/auth/users", get(list_accounts))
}

// --- helpers -----------------------------------------------------------------

/// `403` + `FORBIDDEN` with `details.required` listing the missing permission
/// (`docs/access.md`: any-of semantics; one permission here).
fn forbidden(permission: &str) -> Response {
    let body = ApiError::new(
        ErrorCode::Forbidden,
        format!("permission {permission} required"),
    )
    .with_details(json!({ "required": [permission] }));
    (StatusCode::FORBIDDEN, Json(body)).into_response()
}

fn not_found() -> Response {
    err(StatusCode::NOT_FOUND, ErrorCode::NotFound, "not found")
}

fn invalid_request(message: impl Into<String>) -> Response {
    err(StatusCode::BAD_REQUEST, ErrorCode::InvalidRequest, message)
}

fn conflict(code: ErrorCode, message: impl Into<String>) -> Response {
    err(StatusCode::CONFLICT, code, message)
}

/// Authenticate and require `users.manage` through the computed effective
/// permissions (wildcard `super_admin` covers everything).
async fn require_users_manage(
    headers: &HeaderMap,
    state: &AppState,
    csrf: bool,
) -> Result<Session, Response> {
    let session = if csrf {
        require_csrf(headers, state).await?
    } else {
        require_auth(headers, state).await?
    };
    let effective = match state.db.effective_permissions(&session.username).await {
        Ok(effective) => effective,
        Err(e) => return Err(db_error(e)),
    };
    if !effective.wildcard && !effective.permissions.iter().any(|p| p == PERM_USERS_MANAGE) {
        return Err(forbidden(PERM_USERS_MANAGE));
    }
    Ok(session)
}

/// Whether the target of a permission query is the caller's own account
/// (`"me"` included). Self-queries only need a login (`docs/access.md`);
/// anything else needs `users.manage`.
fn is_self_query(user_id: &str, session: &Session) -> bool {
    user_id == "me" || user_id == session.username
}

/// `403` when the caller lacks `users.manage` (used for other-account
/// queries); `Ok(())` when they hold it.
async fn require_users_manage_for_query(
    session: &Session,
    state: &AppState,
) -> Result<(), Response> {
    let effective = match state.db.effective_permissions(&session.username).await {
        Ok(effective) => effective,
        Err(e) => return Err(db_error(e)),
    };
    if !effective.wildcard && !effective.permissions.iter().any(|p| p == PERM_USERS_MANAGE) {
        return Err(forbidden(PERM_USERS_MANAGE));
    }
    Ok(())
}

/// `name` must match `^[a-z][a-z0-9_]{1,31}$` (docs/api.md).
fn valid_role_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_lowercase() {
        return false;
    }
    let rest: String = chars.collect();
    (2..=32).contains(&name.chars().count())
        && rest
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// Validate a requested permission list: catalog membership only, no
/// wildcard, duplicates removed. `Err(response)` on the first unknown name.
fn validate_permissions(permissions: &[String]) -> Result<Vec<String>, Response> {
    let mut out: Vec<String> = Vec::with_capacity(permissions.len());
    for name in permissions {
        if !nastra_core::rbac::is_known_permission(name) {
            return Err(err(
                StatusCode::BAD_REQUEST,
                ErrorCode::UnknownPermission,
                format!("unknown permission {name}"),
            ));
        }
        if !out.iter().any(|existing: &String| existing == name) {
            out.push(name.clone());
        }
    }
    Ok(out)
}

/// Wire shape of one role (`docs/api.md`, RBAC chapter).
fn role_json(role: &RoleRecord, user_count: u64) -> Value {
    json!({
        "id": role.id,
        "name": role.name,
        "label": role.label,
        "is_builtin": role.is_builtin,
        "permissions": role.permissions,
        "description": role.description,
        "user_count": user_count,
        "created_at": role.created_at,
    })
}

/// Compact role shape used inside binding and effective-permission bodies.
fn role_ref_json(role: &RoleRecord) -> Value {
    json!({
        "id": role.id,
        "name": role.name,
        "label": role.label,
        "is_builtin": role.is_builtin,
        "permissions": role.permissions,
    })
}

/// Append one audit entry (`docs/api.md`: rejected attempts are recorded too).
async fn write_audit(
    state: &AppState,
    actor: &str,
    action: &str,
    target: &str,
    detail: Value,
    result: &str,
) {
    let entry = PermissionAuditRecord {
        id: format!("audit_{}", uuid::Uuid::new_v4().simple()),
        at: now_seconds(),
        actor: actor.into(),
        action: action.into(),
        target: target.into(),
        detail,
        result: result.into(),
    };
    if let Err(e) = state.db.insert_permission_audit(&entry).await {
        tracing::error!(%e, action, "failed to write permission audit");
    }
}

// --- request bodies ----------------------------------------------------------

#[derive(Debug, Deserialize)]
struct CreateRoleBody {
    name: String,
    label: String,
    #[serde(default)]
    permissions: Option<Vec<String>>,
    #[serde(default)]
    description: Option<String>,
}

#[derive(Debug, Deserialize)]
struct UpdateRoleBody {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    permissions: Option<Vec<String>>,
    #[serde(default)]
    description: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CheckPermissionsBody {
    #[serde(default)]
    user_id: Option<String>,
    permissions: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct ReplaceRolesBody {
    role_ids: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct AuditQuery {
    #[serde(default)]
    user: Option<String>,
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    action: Option<String>,
    #[serde(default)]
    since: Option<i64>,
    #[serde(default)]
    until: Option<i64>,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
}

// --- roles -------------------------------------------------------------------

async fn list_roles(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_users_manage(&headers, &state, false).await {
        return resp;
    }
    let roles = match state.db.list_roles().await {
        Ok(roles) => roles,
        Err(e) => return db_error(e),
    };
    let roles: Vec<Value> = roles
        .iter()
        .map(|(role, count)| role_json(role, *count))
        .collect();
    Json(json!({ "roles": roles })).into_response()
}

async fn create_role(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<CreateRoleBody>,
) -> Response {
    let session = match require_users_manage(&headers, &state, true).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let name = body.name.trim().to_string();
    if !valid_role_name(&name) {
        write_audit(
            &state,
            &session.username,
            "role.create",
            &name,
            json!({}),
            "failed",
        )
        .await;
        return invalid_request("name must match ^[a-z][a-z0-9_]{1,31}$");
    }
    if body.label.trim().is_empty() {
        write_audit(
            &state,
            &session.username,
            "role.create",
            &name,
            json!({}),
            "failed",
        )
        .await;
        return invalid_request("label is required");
    }
    let permissions = match body.permissions.as_deref() {
        Some(permissions) => match validate_permissions(permissions) {
            Ok(permissions) => permissions,
            Err(resp) => return resp,
        },
        None => Vec::new(),
    };
    if state.db.role_by_name(&name).await.ok().flatten().is_some() {
        write_audit(
            &state,
            &session.username,
            "role.create",
            &name,
            json!({}),
            "failed",
        )
        .await;
        return conflict(
            ErrorCode::RoleNameTaken,
            format!("role {name} already exists"),
        );
    }
    let role = RoleRecord {
        id: format!("custom_{name}"),
        name: name.clone(),
        label: body.label.trim().to_string(),
        description: body.description.unwrap_or_default(),
        is_builtin: false,
        permissions: permissions.clone(),
        created_at: now_seconds(),
    };
    if let Err(e) = state.db.insert_role(&role).await {
        return db_error(e);
    }
    tracing::info!(user = %session.username, role = %role.id, "audit: role created");
    write_audit(
        &state,
        &session.username,
        "role.create",
        &role.id,
        json!({ "permissions": permissions }),
        "ok",
    )
    .await;
    crate::router::json_with_status(StatusCode::CREATED, &role_json(&role, 0))
}

async fn get_role(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_users_manage(&headers, &state, false).await {
        return resp;
    }
    match state.db.role_by_id(&id).await {
        Ok(Some(role)) => {
            let count = state.db.role_user_count(&role.id).await.unwrap_or(0);
            Json(role_json(&role, count)).into_response()
        }
        Ok(None) => not_found(),
        Err(e) => db_error(e),
    }
}

async fn update_role(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<UpdateRoleBody>,
) -> Response {
    let session = match require_users_manage(&headers, &state, true).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let role = match state.db.role_by_id(&id).await {
        Ok(Some(role)) => role,
        Ok(None) => return not_found(),
        Err(e) => return db_error(e),
    };
    // Builtin roles: only label and description are editable.
    if role.is_builtin && (body.name.is_some() || body.permissions.is_some()) {
        write_audit(
            &state,
            &session.username,
            "role.update",
            &role.id,
            json!({}),
            "failed",
        )
        .await;
        return conflict(
            ErrorCode::RoleImmutable,
            format!("role {} is builtin", role.id),
        );
    }
    let label = body.label.unwrap_or_else(|| role.label.clone());
    if label.trim().is_empty() {
        return invalid_request("label must not be empty");
    }
    let description = body.description.unwrap_or_else(|| role.description.clone());
    let permissions = match body.permissions.as_deref() {
        Some(permissions) => match validate_permissions(permissions) {
            Ok(permissions) => Some(permissions),
            Err(resp) => return resp,
        },
        None => None,
    };
    // Renaming a custom role moves its id (custom_<name>) and its bindings.
    let mut role = role;
    if let Some(name) = body.name.as_deref().map(str::trim) {
        if !valid_role_name(name) {
            write_audit(
                &state,
                &session.username,
                "role.update",
                &role.id,
                json!({}),
                "failed",
            )
            .await;
            return invalid_request("name must match ^[a-z][a-z0-9_]{1,31}$");
        }
        if name != role.name && state.db.role_by_name(name).await.ok().flatten().is_some() {
            write_audit(
                &state,
                &session.username,
                "role.update",
                &role.id,
                json!({}),
                "failed",
            )
            .await;
            return conflict(
                ErrorCode::RoleNameTaken,
                format!("role {name} already exists"),
            );
        }
        if name != role.name {
            let new_id = format!("custom_{name}");
            if let Err(e) = state.db.rename_role(&role.id, &new_id, name).await {
                return db_error(e);
            }
            role.id = new_id;
            role.name = name.to_string();
            tracing::info!(user = %session.username, role = %name, "audit: role renamed");
        }
    }
    if let Err(e) = state
        .db
        .update_role(&role.id, label.trim(), &description, permissions.as_deref())
        .await
    {
        return db_error(e);
    }
    tracing::info!(user = %session.username, role = %role.id, "audit: role updated");
    write_audit(
        &state,
        &session.username,
        "role.update",
        &role.id,
        json!({ "permissions": permissions }),
        "ok",
    )
    .await;
    let updated = state.db.role_by_id(&role.id).await.ok().flatten();
    let count = state.db.role_user_count(&role.id).await.unwrap_or(0);
    Json(role_json(updated.as_ref().unwrap_or(&role), count)).into_response()
}

async fn delete_role(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let session = match require_users_manage(&headers, &state, true).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let role = match state.db.role_by_id(&id).await {
        Ok(Some(role)) => role,
        Ok(None) => return not_found(),
        Err(e) => return db_error(e),
    };
    if role.is_builtin {
        write_audit(
            &state,
            &session.username,
            "role.delete",
            &role.id,
            json!({}),
            "failed",
        )
        .await;
        return conflict(
            ErrorCode::RoleImmutable,
            format!("role {} is builtin", role.id),
        );
    }
    if state.db.role_user_count(&role.id).await.unwrap_or(0) > 0 {
        write_audit(
            &state,
            &session.username,
            "role.delete",
            &role.id,
            json!({}),
            "failed",
        )
        .await;
        return conflict(
            ErrorCode::RoleInUse,
            format!("role {} is still bound to users", role.id),
        );
    }
    match state.db.delete_role(&role.id).await {
        Ok(true) => {
            tracing::info!(user = %session.username, role = %role.id, "audit: role deleted");
            write_audit(
                &state,
                &session.username,
                "role.delete",
                &role.id,
                json!({}),
                "ok",
            )
            .await;
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(false) => not_found(),
        Err(e) => db_error(e),
    }
}

// --- permission catalog ------------------------------------------------------

async fn list_permissions(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_auth(&headers, &state).await {
        return resp;
    }
    let mut domains: Vec<Value> = Vec::new();
    for domain in nastra_core::rbac::DOMAINS {
        let permissions: Vec<Value> = nastra_core::rbac::PERMISSIONS
            .iter()
            .filter(|p| p.name.split('.').next() == Some(domain.domain))
            .map(|p| {
                json!({
                    "name": p.name,
                    "resource": p.resource.unwrap_or(
                        p.name.split('.').next().unwrap_or(p.name),
                    ),
                    "action": p.action,
                    "description": p.description,
                })
            })
            .collect();
        if !permissions.is_empty() {
            domains.push(json!({
                "domain": domain.domain,
                "label": domain.label,
                "permissions": permissions,
            }));
        }
    }
    Json(json!({ "domains": domains })).into_response()
}

async fn check_permissions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<CheckPermissionsBody>,
) -> Response {
    let session = match require_auth(&headers, &state).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    // Checking another account needs users.manage; self only needs a login.
    let target = body.user_id.unwrap_or_else(|| session.username.clone());
    if !is_self_query(&target, &session)
        && let Err(resp) = require_users_manage_for_query(&session, &state).await
    {
        return resp;
    }
    let user = match state.db.user_by_name(&target).await {
        Ok(Some(user)) => user,
        Ok(None) => return not_found(),
        Err(e) => return db_error(e),
    };
    let effective = match state.db.effective_permissions(&user.username).await {
        Ok(effective) => effective,
        Err(e) => return db_error(e),
    };
    // Unknown catalog names always land in `denied`, never an error
    // (docs/api.md: 有任一权限不通过不影响其余项返回).
    let (allowed, denied): (Vec<String>, Vec<String>) =
        body.permissions.iter().cloned().partition(|name| {
            nastra_core::rbac::is_known_permission(&name)
                && (effective.wildcard || effective.permissions.iter().any(|p| *p == *name))
        });
    Json(json!({ "allowed": allowed, "denied": denied })).into_response()
}

// --- user role bindings ------------------------------------------------------

/// Resolve `{id}` ("me" allowed) to a stored account, mapping errors to
/// responses.
async fn resolve_user(
    state: &AppState,
    id: &str,
    session: &Session,
) -> Result<nastra_core::db::StoredUser, Response> {
    let name = if id == "me" { &session.username } else { id };
    match state.db.user_by_name(name).await {
        Ok(Some(user)) => Ok(user),
        Ok(None) => Err(not_found()),
        Err(e) => Err(db_error(e)),
    }
}

async fn list_user_roles(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let session = match require_users_manage(&headers, &state, false).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let user = match resolve_user(&state, &id, &session).await {
        Ok(user) => user,
        Err(resp) => return resp,
    };
    let ids = match state.db.list_user_role_ids(&user.username).await {
        Ok(ids) => ids,
        Err(e) => return db_error(e),
    };
    let mut roles = Vec::new();
    for role_id in &ids {
        if let Some(role) = state.db.role_by_id(role_id).await.ok().flatten() {
            roles.push(role_ref_json(&role));
        }
    }
    Json(json!({ "user_id": user.username, "roles": roles })).into_response()
}

async fn replace_user_roles(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<ReplaceRolesBody>,
) -> Response {
    let session = match require_users_manage(&headers, &state, true).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let user = match resolve_user(&state, &id, &session).await {
        Ok(user) => user,
        Err(resp) => return resp,
    };
    // Nobody may change their own bindings, super_admin included
    // (docs/access.md: 避免自我提权或把自己锁死).
    if user.username == session.username {
        write_audit(
            &state,
            &session.username,
            "user.roles.replace",
            &user.username,
            json!({ "role_ids": body.role_ids }),
            "failed",
        )
        .await;
        return invalid_request("cannot change your own role bindings");
    }
    let mut role_ids: Vec<String> = Vec::with_capacity(body.role_ids.len());
    for role_id in &body.role_ids {
        if !role_ids.iter().any(|existing: &String| existing == role_id) {
            role_ids.push(role_id.clone());
        }
    }
    for role_id in &role_ids {
        if state.db.role_by_id(role_id).await.ok().flatten().is_none() {
            write_audit(
                &state,
                &session.username,
                "user.roles.replace",
                &user.username,
                json!({ "role_ids": role_ids }),
                "failed",
            )
            .await;
            return invalid_request(format!("unknown role {role_id}"));
        }
        if role_id == "super_admin" {
            write_audit(
                &state,
                &session.username,
                "user.roles.replace",
                &user.username,
                json!({ "role_ids": role_ids }),
                "failed",
            )
            .await;
            return conflict(
                ErrorCode::RoleImmutable,
                "super_admin cannot be assigned or removed",
            );
        }
    }
    // The initializing admin always keeps super_admin.
    if user.username == "admin" && !role_ids.iter().any(|r| r == "super_admin") {
        write_audit(
            &state,
            &session.username,
            "user.roles.replace",
            &user.username,
            json!({ "role_ids": role_ids }),
            "failed",
        )
        .await;
        return conflict(
            ErrorCode::RoleImmutable,
            "the initializing admin must keep super_admin",
        );
    }
    if let Err(e) = state.db.replace_user_roles(&user.username, &role_ids).await {
        return db_error(e);
    }
    tracing::info!(
        user = %session.username,
        target = %user.username,
        roles = ?role_ids,
        "audit: user roles replaced"
    );
    write_audit(
        &state,
        &session.username,
        "user.roles.replace",
        &user.username,
        json!({ "role_ids": role_ids }),
        "ok",
    )
    .await;
    let mut roles = Vec::new();
    for role_id in &role_ids {
        if let Some(role) = state.db.role_by_id(role_id).await.ok().flatten() {
            roles.push(json!({ "id": role.id, "name": role.name, "label": role.label }));
        }
    }
    Json(json!({ "user_id": user.username, "roles": roles })).into_response()
}

async fn revoke_user_role(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, role_id)): Path<(String, String)>,
) -> Response {
    let session = match require_users_manage(&headers, &state, true).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let user = match resolve_user(&state, &id, &session).await {
        Ok(user) => user,
        Err(resp) => return resp,
    };
    if user.username == session.username {
        write_audit(
            &state,
            &session.username,
            "user.roles.revoke",
            &user.username,
            json!({ "role_id": role_id }),
            "failed",
        )
        .await;
        return invalid_request("cannot change your own role bindings");
    }
    if role_id == "super_admin" {
        write_audit(
            &state,
            &session.username,
            "user.roles.revoke",
            &user.username,
            json!({ "role_id": role_id }),
            "failed",
        )
        .await;
        return conflict(
            ErrorCode::RoleImmutable,
            "super_admin cannot be assigned or removed",
        );
    }
    match state.db.remove_user_role(&user.username, &role_id).await {
        Ok(true) => {
            tracing::info!(
                user = %session.username,
                target = %user.username,
                role = %role_id,
                "audit: user role revoked"
            );
            write_audit(
                &state,
                &session.username,
                "user.roles.revoke",
                &user.username,
                json!({ "role_id": role_id }),
                "ok",
            )
            .await;
            StatusCode::NO_CONTENT.into_response()
        }
        // Removing an unbound role is an explicit error, not idempotent
        // (docs/api.md RBAC chapter).
        Ok(false) => {
            write_audit(
                &state,
                &session.username,
                "user.roles.revoke",
                &user.username,
                json!({ "role_id": role_id }),
                "failed",
            )
            .await;
            not_found()
        }
        Err(e) => db_error(e),
    }
}

async fn effective_permissions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let session = match require_auth(&headers, &state).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    // Checking another account needs users.manage; self only needs a login.
    if !is_self_query(&id, &session)
        && let Err(resp) = require_users_manage_for_query(&session, &state).await
    {
        return resp;
    }
    let user = match resolve_user(&state, &id, &session).await {
        Ok(user) => user,
        Err(resp) => return resp,
    };
    let effective = match state.db.effective_permissions(&user.username).await {
        Ok(effective) => effective,
        Err(e) => return db_error(e),
    };
    let mut roles = Vec::new();
    for role_id in state
        .db
        .list_user_role_ids(&user.username)
        .await
        .unwrap_or_default()
    {
        if let Some(role) = state.db.role_by_id(&role_id).await.ok().flatten() {
            roles.push(json!({ "id": role.id, "name": role.name, "label": role.label }));
        }
    }
    Json(json!({
        "user_id": user.username,
        "roles": roles,
        "wildcard": effective.wildcard,
        "permissions": effective.permissions,
        "denied_permissions": effective.denied,
    }))
    .into_response()
}

// --- permission audit --------------------------------------------------------

async fn audit_permissions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<AuditQuery>,
) -> Response {
    if let Err(resp) = require_users_manage(&headers, &state, false).await {
        return resp;
    }
    // limit 默认 50、上限 200（docs/api.md）.
    let limit = query.limit.unwrap_or(50).clamp(1, 200) as usize;
    let filter = AuditFilter {
        user: query.user.clone(),
        role: query.role.clone(),
        action: query.action.clone(),
        since: query.since.map(|v| v.max(0) as u64),
        until: query.until.map(|v| v.max(0) as u64),
        cursor: query.cursor.clone(),
        limit,
    };
    match state.db.query_permission_audit(&filter).await {
        Ok(page) => {
            let items: Vec<Value> = page
                .items
                .iter()
                .map(|item| {
                    json!({
                        "id": item.id,
                        "at": item.at,
                        "actor": item.actor,
                        "action": item.action,
                        "target": item.target,
                        "detail": item.detail,
                        "result": item.result,
                    })
                })
                .collect();
            Json(json!({ "items": items, "next_cursor": page.next_cursor })).into_response()
        }
        Err(e) => db_error(e),
    }
}

// --- accounts ----------------------------------------------------------------

async fn list_accounts(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_users_manage(&headers, &state, false).await {
        return resp;
    }
    let users = match state.db.list_users().await {
        Ok(users) => users,
        Err(e) => return db_error(e),
    };
    let mut accounts = Vec::new();
    for user in users {
        let roles = state
            .db
            .list_user_role_ids(&user.username)
            .await
            .unwrap_or_default();
        // Legacy `role` mapping (docs/api.md): super_admin/admin → "admin",
        // otherwise "user".
        let coarse = if roles.iter().any(|r| r == "super_admin" || r == "admin") {
            "admin"
        } else {
            "user"
        };
        accounts.push(json!({
            "id": user.username,
            "username": user.username,
            "role": coarse,
            "roles": roles,
            "two_factor_enabled": user.totp_secret.is_some(),
            "created_at": user.created_at,
        }));
    }
    Json(json!({ "users": accounts })).into_response()
}
