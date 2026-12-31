//! Device token repository (`docs/access.md`: one revocable token per device).

use super::{Db, DbError, int_col, text_col};

/// A device token row. Only the SHA-256 digest of the token is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceTokenRecord {
    pub id: String,
    pub username: String,
    pub token_hash: String,
    pub created_at: u64,
    pub revoked: bool,
}

impl Db {
    pub async fn create_device_token(&self, token: &DeviceTokenRecord) -> Result<(), DbError> {
        let conn = self.conn().await;
        conn.execute(
            "INSERT INTO device_tokens (id, username, token_hash, created_at, revoked)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            (
                token.id.clone(),
                token.username.clone(),
                token.token_hash.clone(),
                token.created_at as i64,
                i64::from(token.revoked),
            ),
        )
        .await?;
        Ok(())
    }

    /// Find an active (not revoked) device token by its digest.
    pub async fn device_token_by_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<DeviceTokenRecord>, DbError> {
        let conn = self.conn().await;
        let mut rows = conn
            .query(
                "SELECT id, username, token_hash, created_at, revoked
                 FROM device_tokens WHERE token_hash = ?1 AND revoked = 0",
                (token_hash,),
            )
            .await?;
        match rows.next().await? {
            Some(row) => Ok(Some(DeviceTokenRecord {
                id: text_col(&row, 0)?,
                username: text_col(&row, 1)?,
                token_hash: text_col(&row, 2)?,
                created_at: int_col(&row, 3)? as u64,
                revoked: int_col(&row, 4)? != 0,
            })),
            None => Ok(None),
        }
    }

    /// Revoke a token immediately; returns false when the id is unknown.
    pub async fn revoke_device_token(&self, id: &str) -> Result<bool, DbError> {
        let conn = self.conn().await;
        let changed = conn
            .execute("UPDATE device_tokens SET revoked = 1 WHERE id = ?1", (id,))
            .await?;
        Ok(changed > 0)
    }

    /// Look up a token row by its id regardless of revocation state.
    pub async fn device_token_by_id(&self, id: &str) -> Result<Option<DeviceTokenRecord>, DbError> {
        let conn = self.conn().await;
        let mut rows = conn
            .query(
                "SELECT id, username, token_hash, created_at, revoked
                 FROM device_tokens WHERE id = ?1",
                (id,),
            )
            .await?;
        match rows.next().await? {
            Some(row) => Ok(Some(DeviceTokenRecord {
                id: text_col(&row, 0)?,
                username: text_col(&row, 1)?,
                token_hash: text_col(&row, 2)?,
                created_at: int_col(&row, 3)? as u64,
                revoked: int_col(&row, 4)? != 0,
            })),
            None => Ok(None),
        }
    }

    /// List active tokens of one user, newest first.
    pub async fn list_device_tokens(
        &self,
        username: &str,
    ) -> Result<Vec<DeviceTokenRecord>, DbError> {
        let conn = self.conn().await;
        let mut rows = conn
            .query(
                "SELECT id, username, token_hash, created_at, revoked
                 FROM device_tokens
                 WHERE username = ?1 AND revoked = 0
                 ORDER BY created_at DESC",
                (username,),
            )
            .await?;
        let mut tokens = Vec::new();
        while let Some(row) = rows.next().await? {
            tokens.push(DeviceTokenRecord {
                id: text_col(&row, 0)?,
                username: text_col(&row, 1)?,
                token_hash: text_col(&row, 2)?,
                created_at: int_col(&row, 3)? as u64,
                revoked: int_col(&row, 4)? != 0,
            });
        }
        Ok(tokens)
    }

    pub async fn revoke_all_device_tokens(&self, username: &str) -> Result<u64, DbError> {
        let conn = self.conn().await;
        let changed = conn
            .execute(
                "UPDATE device_tokens SET revoked = 1 WHERE username = ?1 AND revoked = 0",
                (username,),
            )
            .await?;
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_util::migrated_db;

    #[tokio::test]
    async fn create_lookup_and_revoke_device_token() {
        let dir = tempfile::tempdir().unwrap();
        let db = migrated_db(dir.path()).await;
        db.create_user(&super::super::users::NewUser {
            username: "admin".into(),
            password_hash: "hash".into(),
            role: super::super::users::Role::Admin,
            linux_user: None,
            linux_uid: None,
        })
        .await
        .unwrap();

        let token = DeviceTokenRecord {
            id: "tok-1".into(),
            username: "admin".into(),
            token_hash: "digest-1".into(),
            created_at: 100,
            revoked: false,
        };
        db.create_device_token(&token).await.unwrap();
        assert_eq!(
            db.device_token_by_hash("digest-1").await.unwrap(),
            Some(token)
        );
        assert!(db.revoke_device_token("tok-1").await.unwrap());
        assert_eq!(db.device_token_by_hash("digest-1").await.unwrap(), None);
        assert!(!db.revoke_device_token("missing").await.unwrap());
    }

    #[tokio::test]
    async fn list_device_tokens_returns_only_active() {
        let dir = tempfile::tempdir().unwrap();
        let db = migrated_db(dir.path()).await;
        db.create_user(&super::super::users::NewUser {
            username: "admin".into(),
            password_hash: "hash".into(),
            role: super::super::users::Role::Admin,
            linux_user: None,
            linux_uid: None,
        })
        .await
        .unwrap();

        for (id, created_at, revoked) in [
            ("tok-a", 100u64, false),
            ("tok-b", 200, false),
            ("tok-c", 300, true),
        ] {
            db.create_device_token(&DeviceTokenRecord {
                id: id.into(),
                username: "admin".into(),
                token_hash: format!("hash-{id}"),
                created_at,
                revoked,
            })
            .await
            .unwrap();
        }
        let listed = db.list_device_tokens("admin").await.unwrap();
        let ids: Vec<&str> = listed.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, vec!["tok-b", "tok-a"]);
        // Another user sees nothing.
        assert!(db.list_device_tokens("other").await.unwrap().is_empty());
    }
}
