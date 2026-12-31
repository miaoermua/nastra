//! Job repository (`docs/tasks.md`): job records survive `nastra-web`
//! restarts so history can still be queried.

use super::{Db, DbError, int_col, opt_int_col, opt_text_col, text_col};
use nastra_protocol::JobStatus;

/// A stored job row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobRecord {
    pub id: String,
    pub status: JobStatus,
    pub action: String,
    pub target: String,
    pub progress: Option<u8>,
    pub result: Option<String>,
    pub error_code: Option<String>,
    pub error: Option<String>,
    pub created_at: u64,
    pub started_at: Option<u64>,
    pub finished_at: Option<u64>,
}

const JOB_COLUMNS: &str = "id, status, action, target, progress, result, error_code, error, created_at, started_at, finished_at";

fn status_to_str(status: JobStatus) -> &'static str {
    match status {
        JobStatus::Queued => "queued",
        JobStatus::Running => "running",
        JobStatus::Succeeded => "succeeded",
        JobStatus::Failed => "failed",
        JobStatus::Cancelled => "cancelled",
    }
}

fn status_from_str(value: &str) -> Option<JobStatus> {
    match value {
        "queued" => Some(JobStatus::Queued),
        "running" => Some(JobStatus::Running),
        "succeeded" => Some(JobStatus::Succeeded),
        "failed" => Some(JobStatus::Failed),
        "cancelled" => Some(JobStatus::Cancelled),
        _ => None,
    }
}

fn row_to_job(row: &turso::Row) -> Result<JobRecord, DbError> {
    let raw = text_col(row, 1)?;
    let status = status_from_str(&raw).ok_or_else(|| DbError::Schema {
        version: 0,
        detail: format!("unknown job status: {raw}"),
    })?;
    Ok(JobRecord {
        id: text_col(row, 0)?,
        status,
        action: text_col(row, 2)?,
        target: text_col(row, 3)?,
        progress: opt_int_col(row, 4)?.map(|v| v as u8),
        result: opt_text_col(row, 5)?,
        error_code: opt_text_col(row, 6)?,
        error: opt_text_col(row, 7)?,
        created_at: int_col(row, 8)? as u64,
        started_at: opt_int_col(row, 9)?.map(|v| v as u64),
        finished_at: opt_int_col(row, 10)?.map(|v| v as u64),
    })
}

impl Db {
    pub async fn insert_job(&self, job: &JobRecord) -> Result<(), DbError> {
        let conn = self.conn().await;
        conn.execute(
            "INSERT INTO jobs (id, status, action, target, progress, result, error_code, error, created_at, started_at, finished_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            (
                job.id.clone(),
                status_to_str(job.status),
                job.action.clone(),
                job.target.clone(),
                job.progress.map(i64::from),
                job.result.clone(),
                job.error_code.clone(),
                job.error.clone(),
                job.created_at as i64,
                job.started_at.map(|v| v as i64),
                job.finished_at.map(|v| v as i64),
            ),
        )
        .await?;
        Ok(())
    }

    pub async fn job_by_id(&self, id: &str) -> Result<Option<JobRecord>, DbError> {
        let conn = self.conn().await;
        let mut rows = conn
            .query(
                &format!("SELECT {JOB_COLUMNS} FROM jobs WHERE id = ?1"),
                (id,),
            )
            .await?;
        match rows.next().await? {
            Some(row) => Ok(Some(row_to_job(&row)?)),
            None => Ok(None),
        }
    }

    /// Update a job's state. `started_at` is set the first time the job enters
    /// `running`; `finished_at` is set when it reaches a terminal state.
    // The update touches every mutable column; a params struct would just
    // move the same eight fields around. Kept explicit for the SQL layer.
    #[allow(clippy::too_many_arguments)]
    pub async fn update_job(
        &self,
        id: &str,
        status: JobStatus,
        progress: Option<u8>,
        result: Option<String>,
        error_code: Option<String>,
        error: Option<String>,
        now: u64,
    ) -> Result<bool, DbError> {
        let conn = self.conn().await;
        let now = now as i64;
        let changed = conn
            .execute(
                "UPDATE jobs SET
                    status = ?2,
                    progress = COALESCE(?3, progress),
                    result = COALESCE(?4, result),
                    error_code = COALESCE(?5, error_code),
                    error = COALESCE(?6, error),
                    started_at = CASE WHEN ?2 = 'running' AND started_at IS NULL THEN ?7 ELSE started_at END,
                    finished_at = CASE WHEN ?2 IN ('succeeded', 'failed', 'cancelled') THEN ?7 ELSE finished_at END
                 WHERE id = ?1",
                (
                    id,
                    status_to_str(status),
                    progress.map(i64::from),
                    result,
                    error_code,
                    error,
                    now,
                ),
            )
            .await?;
        Ok(changed > 0)
    }

    /// Most recent jobs, newest first.
    pub async fn recent_jobs(&self, limit: u32) -> Result<Vec<JobRecord>, DbError> {
        let conn = self.conn().await;
        let mut rows = conn
            .query(
                &format!(
                    "SELECT {JOB_COLUMNS} FROM jobs ORDER BY created_at DESC, rowid DESC LIMIT ?1"
                ),
                (i64::from(limit),),
            )
            .await?;
        let mut jobs = Vec::new();
        while let Some(row) = rows.next().await? {
            jobs.push(row_to_job(&row)?);
        }
        Ok(jobs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_util::migrated_db;

    fn sample_job(id: &str) -> JobRecord {
        JobRecord {
            id: id.into(),
            status: JobStatus::Queued,
            action: "restart".into(),
            target: "ssh.service".into(),
            progress: None,
            result: None,
            error_code: None,
            error: None,
            created_at: 1000,
            started_at: None,
            finished_at: None,
        }
    }

    #[tokio::test]
    async fn job_lifecycle_persists_across_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nastra.db");
        let db = migrated_db(dir.path()).await;
        let job = sample_job("job-1");
        db.insert_job(&job).await.unwrap();

        assert!(db.job_by_id("missing").await.unwrap().is_none());
        assert_eq!(db.job_by_id("job-1").await.unwrap(), Some(job));

        // queued -> running records started_at.
        assert!(
            db.update_job(
                "job-1",
                JobStatus::Running,
                Some(10),
                None,
                None,
                None,
                1010
            )
            .await
            .unwrap()
        );
        let running = db.job_by_id("job-1").await.unwrap().unwrap();
        assert_eq!(running.status, JobStatus::Running);
        assert_eq!(running.progress, Some(10));
        assert_eq!(running.started_at, Some(1010));
        assert!(running.finished_at.is_none());

        // running -> failed records finished_at, error_code and error.
        assert!(
            db.update_job(
                "job-1",
                JobStatus::Failed,
                Some(40),
                None,
                Some("SERVICE_NOT_FOUND".into()),
                Some("service foo not found".into()),
                1020,
            )
            .await
            .unwrap()
        );
        let failed = db.job_by_id("job-1").await.unwrap().unwrap();
        assert_eq!(failed.status, JobStatus::Failed);
        assert_eq!(failed.progress, Some(40));
        assert_eq!(failed.error_code.as_deref(), Some("SERVICE_NOT_FOUND"));
        assert_eq!(failed.error.as_deref(), Some("service foo not found"));
        assert_eq!(failed.finished_at, Some(1020));
        assert_eq!(failed.started_at, Some(1010));

        // Unknown ids report false.
        assert!(
            !db.update_job("missing", JobStatus::Running, None, None, None, None, 1)
                .await
                .unwrap()
        );

        // History survives a restart: reopen the same file and read it back.
        drop(db);
        let reopened = Db::open(&path).await.unwrap();
        assert_eq!(reopened.job_by_id("job-1").await.unwrap().unwrap(), failed);

        // Every documented state round-trips through the status column.
        for status in [
            JobStatus::Queued,
            JobStatus::Running,
            JobStatus::Succeeded,
            JobStatus::Failed,
            JobStatus::Cancelled,
        ] {
            let id = format!("job-{}", status_to_str(status));
            let mut job = sample_job(&id);
            job.status = status;
            reopened.insert_job(&job).await.unwrap();
            let stored = reopened.job_by_id(&id).await.unwrap().unwrap();
            assert_eq!(stored.status, status);
        }
    }

    #[tokio::test]
    async fn recent_jobs_are_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        let db = migrated_db(dir.path()).await;
        for (id, created) in [("old", 1u64), ("mid", 2), ("new", 3)] {
            let mut job = sample_job(id);
            job.created_at = created;
            db.insert_job(&job).await.unwrap();
        }
        let recent = db.recent_jobs(2).await.unwrap();
        assert_eq!(
            recent.iter().map(|j| j.id.as_str()).collect::<Vec<_>>(),
            vec!["new", "mid"]
        );
    }
}
