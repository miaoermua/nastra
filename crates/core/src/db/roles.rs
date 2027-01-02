//! RBAC repository: roles, user bindings and the append-only permission
//! audit (`docs/access.md`, 「权限与角色（RBAC，v0.2）」).
//!
//! Builtin role definitions come from [`crate::rbac::builtin_roles`]; the
//! table stores them so label/description edits survive restarts while the
//! permission sets stay fixed (the API refuses to change them).

use super::{Db, DbError, int_col, text_col, unix_seconds};

/// A stored role (builtin or custom).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleRecord {
    pub id: String,
    pub name: String,
    pub label: String,
    pub description: String,
    pub is_builtin: bool,
    pub permissions: Vec<String>,
    pub created_at: u64,
}

/// Computed effective permissions for one user.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EffectivePermissions {
    /// `true` when `super_admin` is bound: the full catalog, denials ignored.
    pub wildcard: bool,
    /// Union of bound roles after implicit-rule expansion (sorted, deduped).
    pub permissions: Vec<String>,
    /// Explicit per-user denials; a reserved field that is always empty in
    /// v0.2 (`docs/access.md`, rule 3).
    pub denied: Vec<String>,
}

/// One append-only permission-audit entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionAuditRecord {
    pub id: String,
    pub at: u64,
    pub actor: String,
    pub action: String,
    pub target: String,
    pub detail: serde_json::Value,
    /// `"ok"` or `"failed"` (rejected attempts are recorded too).
    pub result: String,
}

/// Filters and cursor for `query_permission_audit`.
#[derive(Debug, Clone, Default)]
pub struct AuditFilter {
    /// Match against the acting user or the audited target.
    pub user: Option<String>,
    /// Match against the audited role id/name.
    pub role: Option<String>,
    pub action: Option<String>,
    pub since: Option<u64>,
    pub until: Option<u64>,
    /// Cursor from a previous page (`{at}:{id}` of the last entry).
    pub cursor: Option<String>,
    pub limit: usize,
}

/// One page of audit entries plus the cursor for the next page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditPage {
    pub items: Vec<PermissionAuditRecord>,
    pub next_cursor: Option<String>,
}

const ROLE_COLUMNS: &str = "id, name, label, description, is_builtin, permissions_json, created_at";

fn row_to_role(row: &turso::Row) -> Result<RoleRecord, DbError> {
    let permissions_json = text_col(row, 5)?;
    Ok(RoleRecord {
        id: text_col(row, 0)?,
        name: text_col(row, 1)?,
        label: text_col(row, 2)?,
        description: text_col(row, 3)?,
        is_builtin: int_col(row, 4)? != 0,
        permissions: serde_json::from_str(&permissions_json).unwrap_or_default(),
        created_at: int_col(row, 6)? as u64,
    })
}

fn row_to_audit(row: &turso::Row) -> Result<PermissionAuditRecord, DbError> {
    Ok(PermissionAuditRecord {
        id: text_col(row, 0)?,
        at: int_col(row, 1)? as u64,
        actor: text_col(row, 2)?,
        action: text_col(row, 3)?,
        target: text_col(row, 4)?,
        detail: serde_json::from_str(&text_col(row, 5)?).unwrap_or_default(),
        result: text_col(row, 6)?,
    })
}

impl Db {
    /// Seed the builtin roles and map legacy `users.role` values onto role
    /// bindings. Runs after every migration, so both fresh databases and
    /// upgraded installs converge (`docs/access.md`: `admin` → builtin
    /// `admin`, `user` → `viewer`, and the initializing `admin` account
    /// additionally binds `super_admin`). Idempotent: existing roles are
    /// never overwritten (label/description edits survive), and users who
    /// already hold bindings are left alone.
    pub async fn seed_builtin_roles(&self) -> Result<(), DbError> {
        let now = unix_seconds(std::time::SystemTime::now()) as i64;
        let conn = self.conn().await;
        for role in crate::rbac::builtin_roles() {
            let permissions =
                serde_json::to_string(&role.permissions).map_err(|e| DbError::Schema {
                    version: 6,
                    detail: e.to_string(),
                })?;
            conn.execute(
                "INSERT OR IGNORE INTO roles (id, name, label, description, is_builtin, permissions_json, created_at)
                 VALUES (?1, ?2, ?3, ?4, 1, ?5, ?6)",
                (
                    role.id,
                    role.name,
                    role.label,
                    role.description,
                    permissions,
                    now,
                ),
            )
            .await?;
        }
        drop(conn);

        // Map legacy two-level roles onto bindings for users that hold none.
        let users = self.list_users().await?;
        for user in users {
            let bound = self.list_user_role_ids(&user.username).await?;
            if bound.is_empty() {
                let target = match user.role {
                    super::users::Role::Admin => "admin",
                    super::users::Role::User => "viewer",
                };
                self.add_user_role(&user.username, target).await?;
            }
        }
        // The initializing admin always keeps super_admin
        // (docs/access.md: 不可分配、不可移除).
        if self.user_by_name("admin").await?.is_some()
            && !self
                .list_user_role_ids("admin")
                .await?
                .contains(&"super_admin".to_string())
        {
            self.add_user_role("admin", "super_admin").await?;
        }
        Ok(())
    }

    /// All roles with the number of users bound to each.
    pub async fn list_roles(&self) -> Result<Vec<(RoleRecord, u64)>, DbError> {
        let conn = self.conn().await;
        let mut rows = conn
            .query(
                &format!(
                    "SELECT {ROLE_COLUMNS}, (SELECT COUNT(*) FROM user_roles WHERE user_roles.role_id = roles.id)
                     FROM roles ORDER BY is_builtin DESC, name"
                ),
                (),
            )
            .await?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().await? {
            let role = row_to_role(&row)?;
            let count = int_col(&row, 7)? as u64;
            out.push((role, count));
        }
        Ok(out)
    }

    pub async fn role_by_id(&self, id: &str) -> Result<Option<RoleRecord>, DbError> {
        let conn = self.conn().await;
        let mut rows = conn
            .query(
                &format!("SELECT {ROLE_COLUMNS} FROM roles WHERE id = ?1"),
                (id,),
            )
            .await?;
        match rows.next().await? {
            Some(row) => Ok(Some(row_to_role(&row)?)),
            None => Ok(None),
        }
    }

    pub async fn role_by_name(&self, name: &str) -> Result<Option<RoleRecord>, DbError> {
        let conn = self.conn().await;
        let mut rows = conn
            .query(
                &format!("SELECT {ROLE_COLUMNS} FROM roles WHERE name = ?1"),
                (name,),
            )
            .await?;
        match rows.next().await? {
            Some(row) => Ok(Some(row_to_role(&row)?)),
            None => Ok(None),
        }
    }

    pub async fn insert_role(&self, role: &RoleRecord) -> Result<(), DbError> {
        let permissions =
            serde_json::to_string(&role.permissions).map_err(|e| DbError::Schema {
                version: 6,
                detail: e.to_string(),
            })?;
        let conn = self.conn().await;
        conn.execute(
            "INSERT INTO roles (id, name, label, description, is_builtin, permissions_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            (
                role.id.clone(),
                role.name.clone(),
                role.label.clone(),
                role.description.clone(),
                i64::from(role.is_builtin),
                permissions,
                role.created_at as i64,
            ),
        )
        .await?;
        Ok(())
    }

    /// Update label/description (always allowed) and, when `permissions` is
    /// `Some`, the permission set (custom roles only; the route enforces the
    /// builtin immutability before calling).
    pub async fn update_role(
        &self,
        id: &str,
        label: &str,
        description: &str,
        permissions: Option<&[String]>,
    ) -> Result<bool, DbError> {
        let conn = self.conn().await;
        match permissions {
            Some(permissions) => {
                let json = serde_json::to_string(permissions).map_err(|e| DbError::Schema {
                    version: 6,
                    detail: e.to_string(),
                })?;
                let changed = conn
                    .execute(
                        "UPDATE roles SET label = ?1, description = ?2, permissions_json = ?3 WHERE id = ?4",
                        (label, description, json, id),
                    )
                    .await?;
                Ok(changed > 0)
            }
            None => {
                let changed = conn
                    .execute(
                        "UPDATE roles SET label = ?1, description = ?2 WHERE id = ?3",
                        (label, description, id),
                    )
                    .await?;
                Ok(changed > 0)
            }
        }
    }

    /// Rename a custom role: the id follows the name (`custom_<name>`), and
    /// existing user bindings move to the new id in the same step.
    pub async fn rename_role(
        &self,
        id: &str,
        new_id: &str,
        new_name: &str,
    ) -> Result<bool, DbError> {
        let conn = self.conn().await;
        conn.execute(
            "UPDATE user_roles SET role_id = ?1 WHERE role_id = ?2",
            (new_id, id),
        )
        .await?;
        let changed = conn
            .execute(
                "UPDATE roles SET id = ?1, name = ?2 WHERE id = ?3",
                (new_id, new_name, id),
            )
            .await?;
        Ok(changed > 0)
    }

    pub async fn delete_role(&self, id: &str) -> Result<bool, DbError> {
        let conn = self.conn().await;
        let changed = conn
            .execute("DELETE FROM roles WHERE id = ?1", (id,))
            .await?;
        Ok(changed > 0)
    }

    /// Role ids bound to a user, sorted.
    pub async fn list_user_role_ids(&self, username: &str) -> Result<Vec<String>, DbError> {
        let conn = self.conn().await;
        let mut rows = conn
            .query(
                "SELECT role_id FROM user_roles WHERE username = ?1 ORDER BY role_id",
                (username,),
            )
            .await?;
        let mut ids = Vec::new();
        while let Some(row) = rows.next().await? {
            ids.push(text_col(&row, 0)?);
        }
        Ok(ids)
    }

    pub async fn add_user_role(&self, username: &str, role_id: &str) -> Result<(), DbError> {
        let conn = self.conn().await;
        conn.execute(
            "INSERT OR IGNORE INTO user_roles (username, role_id) VALUES (?1, ?2)",
            (username, role_id),
        )
        .await?;
        Ok(())
    }

    /// Replace every binding of `username` with `role_ids` (deduplicated).
    pub async fn replace_user_roles(
        &self,
        username: &str,
        role_ids: &[String],
    ) -> Result<(), DbError> {
        let conn = self.conn().await;
        conn.execute("DELETE FROM user_roles WHERE username = ?1", (username,))
            .await?;
        for role_id in role_ids {
            conn.execute(
                "INSERT OR IGNORE INTO user_roles (username, role_id) VALUES (?1, ?2)",
                (username, role_id.as_str()),
            )
            .await?;
        }
        Ok(())
    }

    /// Remove one binding; `false` when the user did not hold it.
    pub async fn remove_user_role(&self, username: &str, role_id: &str) -> Result<bool, DbError> {
        let conn = self.conn().await;
        let changed = conn
            .execute(
                "DELETE FROM user_roles WHERE username = ?1 AND role_id = ?2",
                (username, role_id),
            )
            .await?;
        Ok(changed > 0)
    }

    pub async fn role_user_count(&self, role_id: &str) -> Result<u64, DbError> {
        let conn = self.conn().await;
        let mut rows = conn
            .query(
                "SELECT COUNT(*) FROM user_roles WHERE role_id = ?1",
                (role_id,),
            )
            .await?;
        match rows.next().await? {
            Some(row) => Ok(int_col(&row, 0)? as u64),
            None => Ok(0),
        }
    }

    /// Compute the effective permissions of one user (union → implicit
    /// rules → explicit denials, which are reserved and always empty).
    pub async fn effective_permissions(
        &self,
        username: &str,
    ) -> Result<EffectivePermissions, DbError> {
        let ids = self.list_user_role_ids(username).await?;
        if ids.is_empty() {
            return Ok(EffectivePermissions::default());
        }
        let mut union: Vec<String> = Vec::new();
        for id in &ids {
            let Some(role) = self.role_by_id(id).await? else {
                continue;
            };
            if role.permissions.iter().any(|p| p == "*") {
                return Ok(EffectivePermissions {
                    wildcard: true,
                    permissions: crate::rbac::all_permissions(),
                    denied: Vec::new(),
                });
            }
            union.extend(role.permissions.iter().cloned());
        }
        union.sort();
        union.dedup();
        Ok(EffectivePermissions {
            wildcard: false,
            permissions: crate::rbac::expand_permissions(&union),
            denied: Vec::new(),
        })
    }

    /// Append one permission-audit entry (never updated or deleted).
    pub async fn insert_permission_audit(
        &self,
        entry: &PermissionAuditRecord,
    ) -> Result<(), DbError> {
        let detail = serde_json::to_string(&entry.detail).map_err(|e| DbError::Schema {
            version: 6,
            detail: e.to_string(),
        })?;
        let conn = self.conn().await;
        conn.execute(
            "INSERT INTO permission_audit (id, at, actor, action, target, detail_json, result)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            (
                entry.id.clone(),
                entry.at as i64,
                entry.actor.clone(),
                entry.action.clone(),
                entry.target.clone(),
                detail,
                entry.result.clone(),
            ),
        )
        .await?;
        Ok(())
    }

    /// Query the permission audit, newest first, with the same cursor
    /// semantics as the file module (`{at}:{id}` of the last entry).
    pub async fn query_permission_audit(&self, filter: &AuditFilter) -> Result<AuditPage, DbError> {
        let mut sql = String::from(
            "SELECT id, at, actor, action, target, detail_json, result FROM permission_audit",
        );
        let mut conditions: Vec<&str> = Vec::new();
        let mut params: Vec<turso::Value> = Vec::new();
        if let Some(user) = &filter.user {
            conditions.push("(actor = ? OR target = ?)");
            params.push(turso::Value::Text(user.clone()));
            params.push(turso::Value::Text(user.clone()));
        }
        if let Some(role) = &filter.role {
            conditions.push("target = ?");
            params.push(turso::Value::Text(role.clone()));
        }
        if let Some(action) = &filter.action {
            conditions.push("action = ?");
            params.push(turso::Value::Text(action.clone()));
        }
        if let Some(since) = filter.since {
            conditions.push("at >= ?");
            params.push(turso::Value::Integer(since as i64));
        }
        if let Some(until) = filter.until {
            conditions.push("at <= ?");
            params.push(turso::Value::Integer(until as i64));
        }
        if let Some(cursor) = &filter.cursor
            && let Some((at, id)) = cursor.split_once(':')
            && let Ok(at) = at.parse::<i64>()
        {
            conditions.push("(at < ? OR (at = ? AND id < ?))");
            params.push(turso::Value::Integer(at));
            params.push(turso::Value::Integer(at));
            params.push(turso::Value::Text(id.to_string()));
        }
        if !conditions.is_empty() {
            sql.push_str(&format!(" WHERE {}", conditions.join(" AND ")));
        }
        sql.push_str(" ORDER BY at DESC, id DESC LIMIT ?");
        // Fetch one extra row to learn whether another page exists.
        params.push(turso::Value::Integer(
            (filter.limit.saturating_add(1) as i64).max(1),
        ));
        let conn = self.conn().await;
        let mut rows = conn.query(&sql, params).await?;
        let mut items = Vec::new();
        let mut rows_seen = 0usize;
        while let Some(row) = rows.next().await? {
            rows_seen += 1;
            if rows_seen > filter.limit {
                // The extra row only proves another page exists.
                break;
            }
            items.push(row_to_audit(&row)?);
        }
        let next_cursor = if rows_seen > filter.limit && !items.is_empty() {
            let last = items.last().expect("items non-empty");
            Some(format!("{}:{}", last.at, last.id))
        } else {
            None
        };
        Ok(AuditPage { items, next_cursor })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_util::migrated_db;
    use crate::db::users::{NewUser, Role};

    async fn seed_user(db: &Db, username: &str, role: Role) {
        db.create_user(&NewUser {
            username: username.into(),
            password_hash: "hash".into(),
            role,
            linux_user: None,
            linux_uid: None,
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn seeding_maps_legacy_roles_and_keeps_super_admin_on_admin() {
        let dir = tempfile::tempdir().unwrap();
        let db = migrated_db(dir.path()).await;
        db.seed_builtin_roles().await.unwrap();

        // Builtin roles exist exactly once.
        let roles = db.list_roles().await.unwrap();
        assert_eq!(roles.len(), 4);
        assert!(roles.iter().all(|(role, _)| role.is_builtin));
        let admin_role = roles
            .iter()
            .find(|(r, _)| r.id == "admin")
            .unwrap()
            .0
            .clone();
        assert!(!admin_role.permissions.contains(&"users.manage".to_string()));

        // Users created after the seed get bindings from their legacy role.
        seed_user(&db, "alice", Role::Admin).await;
        seed_user(&db, "bob", Role::User).await;
        assert_eq!(db.list_user_role_ids("alice").await.unwrap(), vec!["admin"]);
        assert_eq!(db.list_user_role_ids("bob").await.unwrap(), vec!["viewer"]);

        // Re-seeding is idempotent and never rewrites bindings.
        db.seed_builtin_roles().await.unwrap();
        assert_eq!(db.list_user_role_ids("alice").await.unwrap(), vec!["admin"]);
        assert_eq!(db.list_roles().await.unwrap().len(), 4);
    }

    #[tokio::test]
    async fn effective_permissions_union_and_wildcard() {
        let dir = tempfile::tempdir().unwrap();
        let db = migrated_db(dir.path()).await;
        db.seed_builtin_roles().await.unwrap();
        seed_user(&db, "alice", Role::User).await;

        // Custom role with one permission; bound together with viewer.
        db.insert_role(&RoleRecord {
            id: "custom_ops".into(),
            name: "ops".into(),
            label: "Ops".into(),
            description: String::new(),
            is_builtin: false,
            permissions: vec!["system.services.manage".to_string()],
            created_at: 1000,
        })
        .await
        .unwrap();
        db.add_user_role("alice", "custom_ops").await.unwrap();

        let eff = db.effective_permissions("alice").await.unwrap();
        assert!(!eff.wildcard);
        // `.manage` implies `.read` through the implicit rules.
        assert!(
            eff.permissions
                .contains(&"system.services.manage".to_string())
        );
        assert!(
            eff.permissions
                .contains(&"system.services.read".to_string())
        );
        assert!(eff.permissions.contains(&"logs.read".to_string()));
        assert!(eff.denied.is_empty());

        db.add_user_role("alice", "super_admin").await.unwrap();
        let eff = db.effective_permissions("alice").await.unwrap();
        assert!(eff.wildcard);
        assert_eq!(eff.permissions.len(), 17);
    }

    #[tokio::test]
    async fn role_bindings_replace_and_remove() {
        let dir = tempfile::tempdir().unwrap();
        let db = migrated_db(dir.path()).await;
        db.seed_builtin_roles().await.unwrap();
        seed_user(&db, "bob", Role::User).await;
        assert_eq!(db.list_user_role_ids("bob").await.unwrap(), vec!["viewer"]);

        db.replace_user_roles("bob", &["operator".to_string(), "viewer".to_string()])
            .await
            .unwrap();
        assert_eq!(
            db.list_user_role_ids("bob").await.unwrap(),
            vec!["operator", "viewer"]
        );
        assert!(db.remove_user_role("bob", "viewer").await.unwrap());
        assert!(!db.remove_user_role("bob", "viewer").await.unwrap());
        assert_eq!(
            db.list_user_role_ids("bob").await.unwrap(),
            vec!["operator"]
        );
        assert_eq!(db.role_user_count("operator").await.unwrap(), 1);
    }

    #[tokio::test]
    async fn audit_is_append_only_with_cursor_and_filters() {
        let dir = tempfile::tempdir().unwrap();
        let db = migrated_db(dir.path()).await;
        let entry = |at: u64, action: &str, id: &str| PermissionAuditRecord {
            id: id.into(),
            at,
            actor: "admin".into(),
            action: action.into(),
            target: "alice".into(),
            detail: serde_json::json!({}),
            result: "ok".into(),
        };
        for (at, id) in [(100u64, "a1"), (200, "a2"), (300, "a3")] {
            db.insert_permission_audit(&entry(at, "role.create", id))
                .await
                .unwrap();
        }
        db.insert_permission_audit(&PermissionAuditRecord {
            result: "failed".into(),
            ..entry(150, "role.delete", "a4")
        })
        .await
        .unwrap();

        let page = db
            .query_permission_audit(&AuditFilter {
                limit: 2,
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(page.items.len(), 2);
        assert_eq!(page.items[0].at, 300);
        let cursor = page.next_cursor.clone().unwrap();
        let page2 = db
            .query_permission_audit(&AuditFilter {
                cursor: Some(cursor),
                limit: 2,
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(page2.items.len(), 2);
        assert!(page2.next_cursor.is_none());

        let filtered = db
            .query_permission_audit(&AuditFilter {
                action: Some("role.delete".into()),
                limit: 50,
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(filtered.items.len(), 1);
        assert_eq!(filtered.items[0].result, "failed");

        let by_user = db
            .query_permission_audit(&AuditFilter {
                user: Some("alice".into()),
                limit: 50,
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(by_user.items.len(), 4);

        let since = db
            .query_permission_audit(&AuditFilter {
                since: Some(150),
                limit: 50,
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(since.items.len(), 3);
    }
}
