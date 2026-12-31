//! Key/value settings repository (`settings` table).
//!
//! Holds Nastra's own state that is not a system fact: for example the user's
//! intent to enable or disable a module (`module.<id>.enabled`) before
//! `/etc/nastra/modules.d/` is wired up.

use super::{text_col, Db, DbError};

/// Setting key for a module's enabled intent: `module.<id>.enabled`.
pub fn module_enabled_key(module_id: &str) -> String {
    format!("module.{module_id}.enabled")
}

impl Db {
    pub async fn get_setting(&self, key: &str) -> Result<Option<String>, DbError> {
        let conn = self.conn().await;
        let mut rows = conn
            .query("SELECT value FROM settings WHERE key = ?1", (key,))
            .await?;
        match rows.next().await? {
            Some(row) => Ok(Some(text_col(&row, 0)?)),
            None => Ok(None),
        }
    }

    pub async fn set_setting(&self, key: &str, value: &str) -> Result<(), DbError> {
        let conn = self.conn().await;
        conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            (key, value),
        )
        .await?;
        Ok(())
    }

    pub async fn delete_setting(&self, key: &str) -> Result<bool, DbError> {
        let conn = self.conn().await;
        let changed = conn
            .execute("DELETE FROM settings WHERE key = ?1", (key,))
            .await?;
        Ok(changed > 0)
    }

    /// Stored enable/disable intent for a module, if the user ever toggled it.
    pub async fn module_enabled(&self, module_id: &str) -> Result<Option<bool>, DbError> {
        Ok(self
            .get_setting(&module_enabled_key(module_id))
            .await?
            .map(|v| v == "true"))
    }

    pub async fn set_module_enabled(&self, module_id: &str, enabled: bool) -> Result<(), DbError> {
        self.set_setting(
            &module_enabled_key(module_id),
            if enabled { "true" } else { "false" },
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use crate::db::test_util::migrated_db;

    #[tokio::test]
    async fn settings_roundtrip_and_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let db = migrated_db(dir.path()).await;
        assert_eq!(db.get_setting("missing").await.unwrap(), None);

        db.set_setting("ui.theme", "dark").await.unwrap();
        assert_eq!(
            db.get_setting("ui.theme").await.unwrap().as_deref(),
            Some("dark")
        );
        db.set_setting("ui.theme", "light").await.unwrap();
        assert_eq!(
            db.get_setting("ui.theme").await.unwrap().as_deref(),
            Some("light")
        );
        assert!(db.delete_setting("ui.theme").await.unwrap());
        assert!(!db.delete_setting("ui.theme").await.unwrap());
    }

    #[tokio::test]
    async fn module_enabled_intent_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let db = migrated_db(dir.path()).await;
        assert_eq!(db.module_enabled("services").await.unwrap(), None);
        db.set_module_enabled("services", false).await.unwrap();
        assert_eq!(db.module_enabled("services").await.unwrap(), Some(false));
        db.set_module_enabled("services", true).await.unwrap();
        assert_eq!(db.module_enabled("services").await.unwrap(), Some(true));
        assert_eq!(
            db.get_setting("module.services.enabled")
                .await
                .unwrap()
                .as_deref(),
            Some("true")
        );
    }
}
