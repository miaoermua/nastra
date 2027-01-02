//! Web session repository (`docs/access.md`: HttpOnly cookie + CSRF token,
//! default 7-day lifetime).

use super::{Db, DbError, int_col, opt_int_col, opt_text_col, text_col};

/// A stored web session. `id` is the hash of the cookie value, never the raw
/// cookie secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRecord {
    pub id: String,
    pub username: String,
    pub csrf_token: String,
    pub created_at: u64,
    pub expires_at: u64,
    /// Browser user agent captured at login (`docs/api.md` session list).
    pub user_agent: Option<String>,
    /// Unix seconds of the most recent authenticated request, when known.
    pub last_seen_at: Option<u64>,
}

const SESSION_COLUMNS: &str =
    "id, username, csrf_token, created_at, expires_at, user_agent, last_seen_at";

fn row_to_session(row: &turso::Row) -> Result<SessionRecord, DbError> {
    Ok(SessionRecord {
        id: text_col(row, 0)?,
        username: text_col(row, 1)?,
        csrf_token: text_col(row, 2)?,
        created_at: int_col(row, 3)? as u64,
        expires_at: int_col(row, 4)? as u64,
        user_agent: opt_text_col(row, 5)?,
        last_seen_at: opt_int_col(row, 6)?.map(|value| value as u64),
    })
}

impl Db {
    pub async fn create_session(&self, session: &SessionRecord) -> Result<(), DbError> {
        let conn = self.conn().await;
        conn.execute(
            "INSERT INTO sessions (id, username, csrf_token, created_at, expires_at, user_agent, last_seen_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            (
                session.id.clone(),
                session.username.clone(),
                session.csrf_token.clone(),
                session.created_at as i64,
                session.expires_at as i64,
                session.user_agent.clone(),
                session.last_seen_at.map(|value| value as i64),
            ),
        )
        .await?;
        Ok(())
    }

    /// Live sessions of one user, oldest first (`GET /api/v1/auth/sessions`).
    pub async fn list_user_sessions(
        &self,
        username: &str,
        now: u64,
    ) -> Result<Vec<SessionRecord>, DbError> {
        let conn = self.conn().await;
        let mut rows = conn
            .query(
                &format!(
                    "SELECT {SESSION_COLUMNS} FROM sessions WHERE username = ?1 AND expires_at > ?2
                     ORDER BY created_at"
                ),
                (username, now as i64),
            )
            .await?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().await? {
            out.push(row_to_session(&row)?);
        }
        Ok(out)
    }

    /// Record activity for `last_seen_at` (`docs/api.md`: the session list
    /// shows the most recent request per session).
    pub async fn touch_session(&self, id: &str, now: u64) -> Result<(), DbError> {
        let conn = self.conn().await;
        conn.execute(
            "UPDATE sessions SET last_seen_at = ?1 WHERE id = ?2",
            (now as i64, id),
        )
        .await?;
        Ok(())
    }

    /// Look up a session by its hashed id. Expired sessions are ignored.
    pub async fn session_by_id(
        &self,
        id: &str,
        now: u64,
    ) -> Result<Option<SessionRecord>, DbError> {
        let conn = self.conn().await;
        let mut rows = conn
            .query(
                &format!(
                    "SELECT {SESSION_COLUMNS} FROM sessions WHERE id = ?1 AND expires_at > ?2"
                ),
                (id, now as i64),
            )
            .await?;
        match rows.next().await? {
            Some(row) => Ok(Some(row_to_session(&row)?)),
            None => Ok(None),
        }
    }

    pub async fn delete_session(&self, id: &str) -> Result<bool, DbError> {
        let conn = self.conn().await;
        let changed = conn
            .execute("DELETE FROM sessions WHERE id = ?1", (id,))
            .await?;
        Ok(changed > 0)
    }

    /// Remove sessions whose `expires_at` has passed; returns how many.
    pub async fn purge_expired_sessions(&self, now: u64) -> Result<u64, DbError> {
        let conn = self.conn().await;
        let changed = conn
            .execute("DELETE FROM sessions WHERE expires_at <= ?1", (now as i64,))
            .await?;
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_util::migrated_db;

    async fn seed_user(db: &Db) {
        db.create_user(&super::super::users::NewUser {
            username: "admin".into(),
            password_hash: "hash".into(),
            role: super::super::users::Role::Admin,
            linux_user: None,
            linux_uid: None,
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn create_lookup_expire_and_delete_session() {
        let dir = tempfile::tempdir().unwrap();
        let db = migrated_db(dir.path()).await;
        seed_user(&db).await;

        let session = SessionRecord {
            id: "hash-1".into(),
            username: "admin".into(),
            csrf_token: "csrf-1".into(),
            created_at: 1000,
            expires_at: 2000,
            user_agent: Some("test-agent".into()),
            last_seen_at: None,
        };
        db.create_session(&session).await.unwrap();
        assert_eq!(
            db.session_by_id("hash-1", 1500).await.unwrap(),
            Some(session.clone())
        );

        // Listing and last-seen updates.
        db.touch_session("hash-1", 1500).await.unwrap();
        let listed = db.list_user_sessions("admin", 1500).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].last_seen_at, Some(1500));
        assert_eq!(listed[0].user_agent.as_deref(), Some("test-agent"));
        assert!(
            db.list_user_sessions("admin", 2000)
                .await
                .unwrap()
                .is_empty()
        );
        // Expired sessions are not returned.
        assert_eq!(db.session_by_id("hash-1", 2000).await.unwrap(), None);

        assert_eq!(db.purge_expired_sessions(2000).await.unwrap(), 1);
        assert_eq!(db.session_by_id("hash-1", 1000).await.unwrap(), None);

        db.create_session(&session).await.unwrap();
        assert!(db.delete_session("hash-1").await.unwrap());
        assert!(!db.delete_session("hash-1").await.unwrap());
    }
}
