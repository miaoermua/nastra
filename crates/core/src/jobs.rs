//! Simple in-memory job queue and identifier generation.
//!
//! v0.1 keeps job records in memory; `docs/api.md` calls for durable records in
//! the data layer once Turso is wired in.

use nastra_protocol::{Job, JobStatus};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

#[derive(Debug, Default)]
pub struct JobQueue {
    jobs: VecDeque<Job>,
    next_seq: AtomicU64,
}

impl JobQueue {
    pub fn new() -> Self {
        Self::default()
    }

    /// Enqueue a queued job and return its assigned id.
    pub fn enqueue(&mut self, action: impl Into<String>, target: impl Into<String>) -> String {
        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let job = Job {
            id: format!("job-{}-{}", now, Uuid::new_v4().simple()),
            status: JobStatus::Queued,
            action: action.into(),
            target: target.into(),
            error: None,
            created_at: now,
            finished_at: None,
        };
        let id = job.id.clone();
        self.jobs.push_back(job);
        let _ = seq;
        id
    }

    pub fn get(&self, id: &str) -> Option<&Job> {
        self.jobs.iter().find(|j| j.id == id)
    }

    pub fn set_status(&mut self, id: &str, status: JobStatus, error: Option<String>) -> bool {
        if let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) {
            job.status = status;
            job.error = error;
            if matches!(
                status,
                JobStatus::Succeeded | JobStatus::Failed | JobStatus::Cancelled
            ) {
                job.finished_at = Some(
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs(),
                );
            }
            true
        } else {
            false
        }
    }

    /// Pop the oldest queued job, if any.
    pub fn pop_queued(&mut self) -> Option<Job> {
        let pos = self
            .jobs
            .iter()
            .position(|j| j.status == JobStatus::Queued)?;
        let job = self.jobs.remove(pos)?;
        self.jobs.push_back(job.clone());
        Some(job)
    }

    pub fn list(&self) -> impl Iterator<Item = &Job> {
        self.jobs.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enqueue_and_complete_job() {
        let mut queue = JobQueue::new();
        let id = queue.enqueue("restart", "ssh.service");
        let job = queue.get(&id).unwrap();
        assert_eq!(job.status, JobStatus::Queued);
        assert_eq!(job.action, "restart");
        assert_eq!(job.target, "ssh.service");
        assert!(job.finished_at.is_none());
        assert!(queue.pop_queued().is_some());
        assert!(queue.set_status(&id, JobStatus::Succeeded, None));
        let job = queue.get(&id).unwrap();
        assert_eq!(job.status, JobStatus::Succeeded);
        assert!(job.finished_at.is_some());
        assert!(!queue.set_status("missing", JobStatus::Failed, None));
    }
}
