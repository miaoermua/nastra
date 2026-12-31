//! One-way sync rule repository. The table is created in v0.1 as a placeholder
//! for the rsync-based sync module documented in `docs/modules.md`; it also
//! records the last successful run and its result.

use super::{int_col, opt_int_col, opt_text_col, text_col, Db, DbError};

/// A stored one-way sync rule with its last run record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncRule {
    pub id: String,
    pub source: String,
    pub destination: String,
    pub enabled: bool,
    pub last_success_at: Option<u64>,
    pub last_result: Option<String>,
    pub created_at: u64,
}

/// Fields needed to create a sync rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncRuleInput {
    pub id: String,
    pub source: String,
    pub destination: String,
    pub enabled: bool,
}

const RULE_COLUMNS: &str =
    "id, source, destination, enabled, last_success_at, last_result, created_at";

fn row_to_rule(row: &turso::Row) -> Result<SyncRule, DbError> {
    Ok(SyncRule {
        id: text_col(row, 0)?,
        source: text_col(row, 1)?,
        destination: text_col(row, 2)?,
        enabled: int_col(row, 3)? != 0,
        last_success_at: opt_int_col(row, 4)?.map(|v| v as u64),
        last_result: opt_text_col(row, 5)?,
        created_at: int_col(row, 6)? as u64,
    })
}

impl Db {
    pub async fn create_sync_rule(&self, input: &SyncRuleInput, now: u64) -> Result<(), DbError> {
        let conn = self.conn().await;
        conn.execute(
            "INSERT INTO sync_rules (id, source, destination, direction, enabled, last_success_at, last_result, created_at)
             VALUES (?1, ?2, ?3, 'one-way', ?4, NULL, NULL, ?5)",
            (
                input.id.clone(),
                input.source.clone(),
                input.destination.clone(),
                i64::from(input.enabled),
                now as i64,
            ),
        )
        .await?;
        Ok(())
    }

    pub async fn sync_rule_by_id(&self, id: &str) -> Result<Option<SyncRule>, DbError> {
        let conn = self.conn().await;
        let mut rows = conn
            .query(
                &format!("SELECT {RULE_COLUMNS} FROM sync_rules WHERE id = ?1"),
                (id,),
            )
            .await?;
        match rows.next().await? {
            Some(row) => Ok(Some(row_to_rule(&row)?)),
            None => Ok(None),
        }
    }

    pub async fn list_sync_rules(&self) -> Result<Vec<SyncRule>, DbError> {
        let conn = self.conn().await;
        let mut rows = conn
            .query(
                &format!("SELECT {RULE_COLUMNS} FROM sync_rules ORDER BY created_at, id"),
                (),
            )
            .await?;
        let mut rules = Vec::new();
        while let Some(row) = rows.next().await? {
            rules.push(row_to_rule(&row)?);
        }
        Ok(rules)
    }

    /// Record the outcome of a sync run. `success` updates `last_success_at`;
    /// `result` is always stored as the latest result.
    pub async fn record_sync_result(
        &self,
        id: &str,
        success: bool,
        now: u64,
        result: &str,
    ) -> Result<bool, DbError> {
        let conn = self.conn().await;
        let changed = conn
            .execute(
                "UPDATE sync_rules SET
                    last_success_at = CASE WHEN ?2 = 1 THEN ?3 ELSE last_success_at END,
                    last_result = ?4
                 WHERE id = ?1",
                (id, i64::from(success), now as i64, result),
            )
            .await?;
        Ok(changed > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_util::migrated_db;

    #[tokio::test]
    async fn sync_rule_records_last_success_and_result() {
        let dir = tempfile::tempdir().unwrap();
        let db = migrated_db(dir.path()).await;
        db.create_sync_rule(
            &SyncRuleInput {
                id: "photos".into(),
                source: "/mnt/data/photos".into(),
                destination: "/mnt/backup/photos".into(),
                enabled: true,
            },
            1000,
        )
        .await
        .unwrap();

        let rule = db.sync_rule_by_id("photos").await.unwrap().unwrap();
        assert_eq!(rule.source, "/mnt/data/photos");
        assert!(rule.enabled);
        assert!(rule.last_success_at.is_none());
        assert!(rule.last_result.is_none());

        // A failed run only updates the last result.
        assert!(db
            .record_sync_result("photos", false, 1100, "exit code 23")
            .await
            .unwrap());
        let rule = db.sync_rule_by_id("photos").await.unwrap().unwrap();
        assert_eq!(rule.last_success_at, None);
        assert_eq!(rule.last_result.as_deref(), Some("exit code 23"));

        // A successful run records the time and result.
        assert!(db
            .record_sync_result("photos", true, 1200, "ok: 42 files")
            .await
            .unwrap());
        let rule = db.sync_rule_by_id("photos").await.unwrap().unwrap();
        assert_eq!(rule.last_success_at, Some(1200));
        assert_eq!(rule.last_result.as_deref(), Some("ok: 42 files"));

        assert!(!db
            .record_sync_result("missing", true, 1, "x")
            .await
            .unwrap());
        assert_eq!(db.list_sync_rules().await.unwrap().len(), 1);
    }
}
