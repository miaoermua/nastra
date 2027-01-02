//! User repository (`docs/access.md`): Nastra's own accounts, each optionally
//! mapped to an existing Linux user. `totp_secret` is reserved for TOTP.

use super::{Db, DbError, int_col, opt_int_col, opt_text_col, text_col, unix_seconds};
use std::time::SystemTime;

/// Two-level role model from `docs/access.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Admin,
    User,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::User => "user",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "admin" => Some(Self::Admin),
            "user" => Some(Self::User),
            _ => None,
        }
    }
}

/// A stored Nastra account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredUser {
    pub username: String,
    pub password_hash: String,
    pub role: Role,
    pub linux_user: Option<String>,
    pub linux_uid: Option<u32>,
    pub totp_secret: Option<String>,
    pub created_at: u64,
}

/// Fields for creating a user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewUser {
    pub username: String,
    pub password_hash: String,
    pub role: Role,
    pub linux_user: Option<String>,
    pub linux_uid: Option<u32>,
}

const USER_COLUMNS: &str =
    "username, password_hash, role, linux_user, linux_uid, totp_secret, created_at";

fn row_to_user(row: &turso::Row) -> Result<StoredUser, DbError> {
    let role_raw = text_col(row, 2)?;
    let role = Role::parse(&role_raw).ok_or_else(|| DbError::Schema {
        version: 0,
        detail: format!("unknown role: {role_raw}"),
    })?;
    #[allow(clippy::cast_sign_loss)]
    Ok(StoredUser {
        username: text_col(row, 0)?,
        password_hash: text_col(row, 1)?,
        role,
        linux_user: opt_text_col(row, 3)?,
        linux_uid: opt_int_col(row, 4)?.map(|v| v as u32),
        totp_secret: opt_text_col(row, 5)?,
        created_at: int_col(row, 6)? as u64,
    })
}

impl Db {
    /// Insert a new user. Returns [`DbError::UserExists`] when the name is taken.
    pub async fn create_user(&self, user: &NewUser) -> Result<(), DbError> {
        if self.user_by_name(&user.username).await?.is_some() {
            return Err(DbError::UserExists(user.username.clone()));
        }
        let now = unix_seconds(SystemTime::now()) as i64;
        let conn = self.conn().await;
        conn.execute(
            "INSERT INTO users (username, password_hash, role, linux_user, linux_uid, totp_secret, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6)",
            (
                user.username.clone(),
                user.password_hash.clone(),
                user.role.as_str(),
                user.linux_user.clone(),
                user.linux_uid.map(|v| v as i64),
                now,
            ),
        )
        .await?;
        drop(conn);

        // Users created once the RBAC tables exist also get a role binding
        // mapped from their legacy `users.role` (docs/access.md: admin →
        // builtin `admin`, user → `viewer`). An install still on migration 1
        // has no `user_roles` table yet and simply skips this.
        let conn = self.conn().await;
        let mut rows = conn
            .query(
                "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'user_roles'",
                (),
            )
            .await?;
        if rows.next().await?.is_some() {
            let target = match user.role {
                Role::Admin => "admin",
                Role::User => "viewer",
            };
            conn.execute(
                "INSERT OR IGNORE INTO user_roles (username, role_id) VALUES (?1, ?2)",
                (user.username.clone(), target),
            )
            .await?;
        }
        Ok(())
    }

    pub async fn user_by_name(&self, username: &str) -> Result<Option<StoredUser>, DbError> {
        let conn = self.conn().await;
        let mut rows = conn
            .query(
                &format!("SELECT {USER_COLUMNS} FROM users WHERE username = ?1"),
                (username,),
            )
            .await?;
        match rows.next().await? {
            Some(row) => Ok(Some(row_to_user(&row)?)),
            None => Ok(None),
        }
    }

    /// Replace the stored password hash for `username`.
    pub async fn set_password_hash(&self, username: &str, hash: &str) -> Result<bool, DbError> {
        let conn = self.conn().await;
        let changed = conn
            .execute(
                "UPDATE users SET password_hash = ?1 WHERE username = ?2",
                (hash, username),
            )
            .await?;
        Ok(changed > 0)
    }

    /// Bind a Nastra user to an existing Linux user (`docs/access.md`).
    pub async fn set_linux_mapping(
        &self,
        username: &str,
        linux_user: &str,
        linux_uid: u32,
    ) -> Result<bool, DbError> {
        let conn = self.conn().await;
        let changed = conn
            .execute(
                "UPDATE users SET linux_user = ?1, linux_uid = ?2 WHERE username = ?3",
                (linux_user, linux_uid as i64, username),
            )
            .await?;
        Ok(changed > 0)
    }

    /// Reserved for TOTP enrolment (`docs/access.md`).
    pub async fn set_totp_secret(
        &self,
        username: &str,
        secret: Option<&str>,
    ) -> Result<bool, DbError> {
        let conn = self.conn().await;
        let changed = conn
            .execute(
                "UPDATE users SET totp_secret = ?1 WHERE username = ?2",
                (secret.map(str::to_string), username),
            )
            .await?;
        Ok(changed > 0)
    }

    pub async fn count_users(&self) -> Result<u64, DbError> {
        let conn = self.conn().await;
        let mut rows = conn.query("SELECT COUNT(*) FROM users", ()).await?;
        match rows.next().await? {
            Some(row) => Ok(int_col(&row, 0)? as u64),
            None => Ok(0),
        }
    }

    pub async fn list_users(&self) -> Result<Vec<StoredUser>, DbError> {
        let conn = self.conn().await;
        let mut rows = conn
            .query(
                &format!("SELECT {USER_COLUMNS} FROM users ORDER BY username"),
                (),
            )
            .await?;
        let mut users = Vec::new();
        while let Some(row) = rows.next().await? {
            users.push(row_to_user(&row)?);
        }
        Ok(users)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_util::migrated_db;

    fn new_user(username: &str, role: Role) -> NewUser {
        NewUser {
            username: username.into(),
            password_hash: format!("hash-{username}"),
            role,
            linux_user: None,
            linux_uid: None,
        }
    }

    #[tokio::test]
    async fn create_lookup_and_update_user() {
        let dir = tempfile::tempdir().unwrap();
        let db = migrated_db(dir.path()).await;
        db.create_user(&new_user("admin", Role::Admin))
            .await
            .unwrap();
        assert!(matches!(
            db.create_user(&new_user("admin", Role::Admin)).await,
            Err(DbError::UserExists(_))
        ));

        let user = db.user_by_name("admin").await.unwrap().unwrap();
        assert_eq!(user.role, Role::Admin);
        assert_eq!(user.password_hash, "hash-admin");
        assert!(user.linux_user.is_none());
        assert!(user.totp_secret.is_none());

        assert!(db.set_password_hash("admin", "new-hash").await.unwrap());
        assert_eq!(
            db.user_by_name("admin")
                .await
                .unwrap()
                .unwrap()
                .password_hash,
            "new-hash"
        );
        assert!(!db.set_password_hash("nobody", "x").await.unwrap());

        assert!(db.set_linux_mapping("admin", "miaoer", 1000).await.unwrap());
        let user = db.user_by_name("admin").await.unwrap().unwrap();
        assert_eq!(user.linux_user.as_deref(), Some("miaoer"));
        assert_eq!(user.linux_uid, Some(1000));

        assert!(db.set_totp_secret("admin", Some("JBSWY3DP")).await.unwrap());
        assert_eq!(
            db.user_by_name("admin")
                .await
                .unwrap()
                .unwrap()
                .totp_secret
                .as_deref(),
            Some("JBSWY3DP")
        );

        db.create_user(&new_user("bob", Role::User)).await.unwrap();
        assert_eq!(db.count_users().await.unwrap(), 2);
        let names: Vec<String> = db
            .list_users()
            .await
            .unwrap()
            .into_iter()
            .map(|u| u.username)
            .collect();
        assert_eq!(names, vec!["admin".to_string(), "bob".to_string()]);
    }
}
