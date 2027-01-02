//! WebAuthn passkey and TOTP backup-code repository (`docs/api.md`,
//! "Passkey" and "2FA"). The credential public key is stored as the raw
//! CBOR (COSE key) bytes produced by the authenticator, base64-encoded;
//! backup codes are stored only as SHA-256 digests of the normalized code.

use super::{Db, DbError, int_col, opt_int_col, text_col};

/// A registered WebAuthn credential.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasskeyRecord {
    pub id: String,
    pub username: String,
    /// base64url of the credential id (`rawId` from the browser).
    pub credential_id: String,
    /// The COSE public key, base64 of the raw CBOR bytes.
    pub public_key: String,
    pub sign_count: u32,
    pub name: String,
    pub created_at: u64,
    pub last_used_at: Option<u64>,
}

const PASSKEY_COLUMNS: &str =
    "id, username, credential_id, public_key, sign_count, name, created_at, last_used_at";

fn row_to_passkey(row: &turso::Row) -> Result<PasskeyRecord, DbError> {
    Ok(PasskeyRecord {
        id: text_col(row, 0)?,
        username: text_col(row, 1)?,
        credential_id: text_col(row, 2)?,
        public_key: text_col(row, 3)?,
        sign_count: int_col(row, 4)? as u32,
        name: text_col(row, 5)?,
        created_at: int_col(row, 6)? as u64,
        last_used_at: opt_int_col(row, 7)?.map(|v| v as u64),
    })
}

impl Db {
    pub async fn create_passkey(&self, record: &PasskeyRecord) -> Result<(), DbError> {
        let conn = self.conn().await;
        conn.execute(
            "INSERT INTO passkeys (id, username, credential_id, public_key, sign_count, name, created_at, last_used_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            (
                record.id.clone(),
                record.username.clone(),
                record.credential_id.clone(),
                record.public_key.clone(),
                record.sign_count as i64,
                record.name.clone(),
                record.created_at as i64,
                record.last_used_at.map(|v| v as i64),
            ),
        )
        .await?;
        Ok(())
    }

    /// All passkeys of one user, oldest first.
    pub async fn passkeys_by_user(&self, username: &str) -> Result<Vec<PasskeyRecord>, DbError> {
        let conn = self.conn().await;
        let mut rows = conn
            .query(
                &format!(
                    "SELECT {PASSKEY_COLUMNS} FROM passkeys WHERE username = ?1 ORDER BY created_at, id"
                ),
                (username,),
            )
            .await?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().await? {
            out.push(row_to_passkey(&row)?);
        }
        Ok(out)
    }

    pub async fn passkey_by_id(&self, id: &str) -> Result<Option<PasskeyRecord>, DbError> {
        let conn = self.conn().await;
        let mut rows = conn
            .query(
                &format!("SELECT {PASSKEY_COLUMNS} FROM passkeys WHERE id = ?1"),
                (id,),
            )
            .await?;
        match rows.next().await? {
            Some(row) => Ok(Some(row_to_passkey(&row)?)),
            None => Ok(None),
        }
    }

    /// Look up a credential by its `rawId` (base64url); used on the
    /// unauthenticated passkey login path.
    pub async fn passkey_by_credential_id(
        &self,
        credential_id: &str,
    ) -> Result<Option<PasskeyRecord>, DbError> {
        let conn = self.conn().await;
        let mut rows = conn
            .query(
                &format!("SELECT {PASSKEY_COLUMNS} FROM passkeys WHERE credential_id = ?1"),
                (credential_id,),
            )
            .await?;
        match rows.next().await? {
            Some(row) => Ok(Some(row_to_passkey(&row)?)),
            None => Ok(None),
        }
    }

    /// Rename a passkey; returns false when the id is unknown.
    pub async fn rename_passkey(&self, id: &str, name: &str) -> Result<bool, DbError> {
        let conn = self.conn().await;
        let changed = conn
            .execute("UPDATE passkeys SET name = ?1 WHERE id = ?2", (name, id))
            .await?;
        Ok(changed > 0)
    }

    /// Delete a passkey; returns false when the id is unknown.
    pub async fn delete_passkey(&self, id: &str) -> Result<bool, DbError> {
        let conn = self.conn().await;
        let changed = conn
            .execute("DELETE FROM passkeys WHERE id = ?1", (id,))
            .await?;
        Ok(changed > 0)
    }

    /// Record a successful assertion: new signature counter and last-used time.
    pub async fn update_passkey_usage(
        &self,
        id: &str,
        sign_count: u32,
        last_used_at: u64,
    ) -> Result<bool, DbError> {
        let conn = self.conn().await;
        let changed = conn
            .execute(
                "UPDATE passkeys SET sign_count = ?1, last_used_at = ?2 WHERE id = ?3",
                (sign_count as i64, last_used_at as i64, id),
            )
            .await?;
        Ok(changed > 0)
    }
}

impl Db {
    /// Store one batch of hashed backup codes for a user.
    pub async fn insert_backup_codes(
        &self,
        username: &str,
        hashes: &[String],
        now: u64,
    ) -> Result<(), DbError> {
        let conn = self.conn().await;
        for hash in hashes {
            conn.execute(
                "INSERT INTO totp_backup_codes (id, username, code_hash, used, created_at)
                 VALUES (?1, ?2, ?3, 0, ?4)",
                (
                    uuid::Uuid::new_v4().simple().to_string(),
                    username,
                    hash.as_str(),
                    now as i64,
                ),
            )
            .await?;
        }
        Ok(())
    }

    /// Drop every backup code of a user (re-enrolment or disabling 2FA).
    pub async fn delete_backup_codes(&self, username: &str) -> Result<u64, DbError> {
        let conn = self.conn().await;
        let changed = conn
            .execute(
                "DELETE FROM totp_backup_codes WHERE username = ?1",
                (username,),
            )
            .await?;
        Ok(changed)
    }

    pub async fn count_unused_backup_codes(&self, username: &str) -> Result<u64, DbError> {
        let conn = self.conn().await;
        let mut rows = conn
            .query(
                "SELECT COUNT(*) FROM totp_backup_codes WHERE username = ?1 AND used = 0",
                (username,),
            )
            .await?;
        match rows.next().await? {
            Some(row) => Ok(int_col(&row, 0)? as u64),
            None => Ok(0),
        }
    }

    /// Consume one unused backup code by its digest; returns false when the
    /// code is unknown or already used (each code works exactly once).
    pub async fn consume_backup_code(&self, username: &str, hash: &str) -> Result<bool, DbError> {
        let conn = self.conn().await;
        let changed = conn
            .execute(
                "UPDATE totp_backup_codes SET used = 1
                 WHERE username = ?1 AND code_hash = ?2 AND used = 0",
                (username, hash),
            )
            .await?;
        Ok(changed > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_util::migrated_db;
    use crate::db::{NewUser, Role};

    async fn seed_user(db: &Db) {
        db.create_user(&NewUser {
            username: "admin".into(),
            password_hash: "hash".into(),
            role: Role::Admin,
            linux_user: None,
            linux_uid: None,
        })
        .await
        .unwrap();
    }

    fn record(id: &str, credential_id: &str) -> PasskeyRecord {
        PasskeyRecord {
            id: id.into(),
            username: "admin".into(),
            credential_id: credential_id.into(),
            public_key: "cose-bytes".into(),
            sign_count: 0,
            name: "key".into(),
            created_at: 1000,
            last_used_at: None,
        }
    }

    #[tokio::test]
    async fn passkey_crud_and_usage() {
        let dir = tempfile::tempdir().unwrap();
        let db = migrated_db(dir.path()).await;
        seed_user(&db).await;

        db.create_passkey(&record("pk1", "cred-1")).await.unwrap();
        db.create_passkey(&record("pk2", "cred-2")).await.unwrap();

        let list = db.passkeys_by_user("admin").await.unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(
            db.passkey_by_credential_id("cred-1")
                .await
                .unwrap()
                .unwrap()
                .id,
            "pk1"
        );
        assert_eq!(db.passkey_by_id("pk2").await.unwrap().unwrap().name, "key");

        assert!(db.rename_passkey("pk1", "laptop").await.unwrap());
        assert!(!db.rename_passkey("nope", "x").await.unwrap());
        assert_eq!(
            db.passkey_by_id("pk1").await.unwrap().unwrap().name,
            "laptop"
        );

        assert!(db.update_passkey_usage("pk1", 7, 2000).await.unwrap());
        let used = db.passkey_by_id("pk1").await.unwrap().unwrap();
        assert_eq!(used.sign_count, 7);
        assert_eq!(used.last_used_at, Some(2000));

        assert!(db.delete_passkey("pk2").await.unwrap());
        assert!(!db.delete_passkey("pk2").await.unwrap());
        assert_eq!(db.passkeys_by_user("admin").await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn backup_codes_are_single_use() {
        let dir = tempfile::tempdir().unwrap();
        let db = migrated_db(dir.path()).await;
        seed_user(&db).await;

        db.insert_backup_codes("admin", &["h1".into(), "h2".into()], 1000)
            .await
            .unwrap();
        assert_eq!(db.count_unused_backup_codes("admin").await.unwrap(), 2);

        assert!(db.consume_backup_code("admin", "h1").await.unwrap());
        // A used code never works again.
        assert!(!db.consume_backup_code("admin", "h1").await.unwrap());
        assert_eq!(db.count_unused_backup_codes("admin").await.unwrap(), 1);

        assert_eq!(db.delete_backup_codes("admin").await.unwrap(), 2);
        assert_eq!(db.count_unused_backup_codes("admin").await.unwrap(), 0);
        assert!(!db.consume_backup_code("admin", "h2").await.unwrap());
    }
}
