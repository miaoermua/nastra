//! Per-user notification repository (`docs/api.md`, "通知").
//!
//! Notifications are created by the server when a long-running job finishes
//! or a module reports something worth telling the user, and are read back by
//! `GET /api/v1/notifications`. Items are listed newest first; `cursor` is the
//! id of the last item of the previous page.

use super::{Db, DbError, int_col, opt_text_col, text_col};

/// One stored notification, scoped to a Nastra account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationRecord {
    pub id: String,
    pub username: String,
    pub title: String,
    pub body: String,
    pub created_at: u64,
    pub read: bool,
    /// `info`, `warning` or `error`.
    pub level: String,
    pub link: Option<String>,
}

const COLUMNS: &str = "id, username, title, body, created_at, read, level, link";

fn row_to_notification(row: &turso::Row) -> Result<NotificationRecord, DbError> {
    Ok(NotificationRecord {
        id: text_col(row, 0)?,
        username: text_col(row, 1)?,
        title: text_col(row, 2)?,
        body: text_col(row, 3)?,
        created_at: int_col(row, 4)? as u64,
        read: int_col(row, 5)? != 0,
        level: text_col(row, 6)?,
        link: opt_text_col(row, 7)?,
    })
}

impl Db {
    /// Insert a notification. Fails when the id already exists.
    pub async fn insert_notification(&self, item: &NotificationRecord) -> Result<(), DbError> {
        let conn = self.conn().await;
        conn.execute(
            "INSERT INTO notifications (id, username, title, body, created_at, read, level, link)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            (
                item.id.clone(),
                item.username.clone(),
                item.title.clone(),
                item.body.clone(),
                item.created_at as i64,
                i64::from(item.read),
                item.level.clone(),
                item.link.clone(),
            ),
        )
        .await?;
        Ok(())
    }

    /// Page through a user's notifications, newest first.
    ///
    /// `cursor` is the id of the last item already seen; the page starts right
    /// after it. Returns `(items, next_cursor)` where `next_cursor` is present
    /// only when more rows remain.
    pub async fn list_notifications(
        &self,
        username: &str,
        unread_only: bool,
        limit: u32,
        cursor: Option<&str>,
    ) -> Result<(Vec<NotificationRecord>, Option<String>), DbError> {
        let limit = limit.clamp(1, 500);
        let cursor_created_at = match cursor {
            Some(id) => {
                let conn = self.conn().await;
                let mut rows = conn
                    .query(
                        "SELECT created_at FROM notifications WHERE username = ?1 AND id = ?2",
                        (username, id),
                    )
                    .await?;
                match rows.next().await? {
                    Some(row) => Some(int_col(&row, 0)?),
                    // Unknown cursor: no rows can follow it.
                    None => return Ok((Vec::new(), None)),
                }
            }
            None => None,
        };
        let conn = self.conn().await;
        let unread = i64::from(unread_only);
        let mut rows = conn
            .query(
                &format!(
                    "SELECT {COLUMNS} FROM notifications
                     WHERE username = ?1
                       AND (?2 = 0 OR read = 0)
                       AND (?3 IS NULL OR created_at < ?3
                            OR (created_at = ?3 AND id < ?4))
                     ORDER BY created_at DESC, id DESC
                     LIMIT ?5"
                ),
                (
                    username,
                    unread,
                    cursor_created_at,
                    cursor.unwrap_or(""),
                    i64::from(limit) + 1,
                ),
            )
            .await?;
        let mut items = Vec::new();
        while let Some(row) = rows.next().await? {
            items.push(row_to_notification(&row)?);
        }
        let next_cursor = if items.len() > limit as usize {
            items.truncate(limit as usize);
            items.last().map(|item| item.id.clone())
        } else {
            None
        };
        Ok((items, next_cursor))
    }

    /// Count a user's unread notifications.
    pub async fn unread_notification_count(&self, username: &str) -> Result<u64, DbError> {
        let conn = self.conn().await;
        let mut rows = conn
            .query(
                "SELECT COUNT(*) FROM notifications WHERE username = ?1 AND read = 0",
                (username,),
            )
            .await?;
        match rows.next().await? {
            Some(row) => Ok(int_col(&row, 0)? as u64),
            None => Ok(0),
        }
    }

    /// Mark one notification read. Returns `false` when the id does not exist
    /// for this user.
    pub async fn mark_notification_read(&self, username: &str, id: &str) -> Result<bool, DbError> {
        let conn = self.conn().await;
        let changed = conn
            .execute(
                "UPDATE notifications SET read = 1 WHERE username = ?1 AND id = ?2",
                (username, id),
            )
            .await?;
        Ok(changed > 0)
    }

    /// Mark every unread notification read; returns how many changed.
    pub async fn mark_all_notifications_read(&self, username: &str) -> Result<u64, DbError> {
        let conn = self.conn().await;
        let changed = conn
            .execute(
                "UPDATE notifications SET read = 1 WHERE username = ?1 AND read = 0",
                (username,),
            )
            .await?;
        Ok(changed)
    }

    /// Delete every notification of a user; returns how many were removed.
    pub async fn delete_notifications(&self, username: &str) -> Result<u64, DbError> {
        let conn = self.conn().await;
        let changed = conn
            .execute("DELETE FROM notifications WHERE username = ?1", (username,))
            .await?;
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_util::migrated_db;

    fn item(id: &str, user: &str, created_at: u64, read: bool) -> NotificationRecord {
        NotificationRecord {
            id: id.into(),
            username: user.into(),
            title: format!("title {id}"),
            body: format!("body {id}"),
            created_at,
            read,
            level: "info".into(),
            link: None,
        }
    }

    #[tokio::test]
    async fn lists_newest_first_with_paging_and_unread_count() {
        let dir = tempfile::tempdir().unwrap();
        let db = migrated_db(dir.path()).await;
        for (id, at, read) in [("n1", 100, true), ("n2", 200, false), ("n3", 300, false)] {
            db.insert_notification(&item(id, "admin", at, read))
                .await
                .unwrap();
        }
        db.insert_notification(&item("other", "someone", 400, false))
            .await
            .unwrap();

        let (page, next) = db
            .list_notifications("admin", false, 2, None)
            .await
            .unwrap();
        assert_eq!(
            page.iter().map(|n| n.id.as_str()).collect::<Vec<_>>(),
            vec!["n3", "n2"]
        );
        let cursor = next.expect("more rows remain");

        let (page, next) = db
            .list_notifications("admin", false, 2, Some(&cursor))
            .await
            .unwrap();
        assert_eq!(
            page.iter().map(|n| n.id.as_str()).collect::<Vec<_>>(),
            vec!["n1"]
        );
        assert!(next.is_none());

        let (unread, _) = db
            .list_notifications("admin", true, 10, None)
            .await
            .unwrap();
        assert_eq!(
            unread.iter().map(|n| n.id.as_str()).collect::<Vec<_>>(),
            vec!["n3", "n2"]
        );
        assert_eq!(db.unread_notification_count("admin").await.unwrap(), 2);
        assert_eq!(db.unread_notification_count("someone").await.unwrap(), 1);

        // Unknown cursor yields an empty page.
        let (page, next) = db
            .list_notifications("admin", false, 10, Some("missing"))
            .await
            .unwrap();
        assert!(page.is_empty() && next.is_none());
    }

    #[tokio::test]
    async fn marks_read_and_deletes_per_user() {
        let dir = tempfile::tempdir().unwrap();
        let db = migrated_db(dir.path()).await;
        db.insert_notification(&item("a", "admin", 1, false))
            .await
            .unwrap();
        db.insert_notification(&item("b", "admin", 2, false))
            .await
            .unwrap();
        db.insert_notification(&item("c", "other", 3, false))
            .await
            .unwrap();

        // Cannot mark someone else's notification.
        assert!(!db.mark_notification_read("admin", "c").await.unwrap());
        assert!(db.mark_notification_read("admin", "a").await.unwrap());
        assert_eq!(db.unread_notification_count("admin").await.unwrap(), 1);

        assert_eq!(db.mark_all_notifications_read("admin").await.unwrap(), 1);
        assert_eq!(db.unread_notification_count("admin").await.unwrap(), 0);
        assert_eq!(db.unread_notification_count("other").await.unwrap(), 1);

        assert_eq!(db.delete_notifications("admin").await.unwrap(), 2);
        assert_eq!(db.unread_notification_count("other").await.unwrap(), 1);
    }
}
