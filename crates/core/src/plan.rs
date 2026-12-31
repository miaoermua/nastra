//! Two-step plans for dangerous operations, per `docs/api.md`.
//!
//! A plan is valid for 10 minutes and bound to a fingerprint of the resources
//! it affects. Before applying, the caller recomputes the fingerprint; if it
//! changed, the plan is stale and must be regenerated.

use nastra_protocol::{Plan, PlanStep};
use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub const PLAN_TTL: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanError {
    NotFound,
    Expired,
    Stale,
}

/// Stored plan with its expected resource fingerprint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredPlan {
    pub plan: Plan,
    expected_fingerprint: String,
}

impl StoredPlan {
    pub fn new(
        action: impl Into<String>,
        target: impl Into<String>,
        steps: Vec<PlanStep>,
        impact: impl Into<String>,
        resource_fingerprint: impl Into<String>,
        now: SystemTime,
    ) -> Self {
        let created = unix_seconds(now);
        let expires = unix_seconds(now + PLAN_TTL);
        let fingerprint = resource_fingerprint.into();
        Self {
            plan: Plan {
                id: Uuid::new_v4().to_string(),
                action: action.into(),
                target: target.into(),
                steps,
                impact: impact.into(),
                resource_fingerprint: fingerprint.clone(),
                created_at: created,
                expires_at: expires,
            },
            expected_fingerprint: fingerprint,
        }
    }

    pub fn is_expired(&self, now: SystemTime) -> bool {
        unix_seconds(now) >= self.plan.expires_at
    }

    pub fn is_stale(&self, current_fingerprint: &str, now: SystemTime) -> bool {
        self.is_expired(now) || self.expected_fingerprint != current_fingerprint
    }
}

/// In-memory plan store with fingerprint verification.
#[derive(Debug, Default)]
pub struct PlanStore {
    plans: HashMap<String, StoredPlan>,
}

impl PlanStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn create(&mut self, plan: StoredPlan) -> Plan {
        let out = plan.plan.clone();
        self.plans.insert(out.id.clone(), plan);
        out
    }

    pub fn get(&self, id: &str) -> Option<&Plan> {
        self.plans.get(id).map(|p| &p.plan)
    }

    /// Consume a plan only if it exists, is unexpired, and the resource
    /// fingerprint still matches. On failure the plan is left untouched so
    /// clients can inspect or regenerate it.
    pub fn take(
        &mut self,
        id: &str,
        current_fingerprint: &str,
        now: SystemTime,
    ) -> Result<Plan, PlanError> {
        let stale = match self.plans.get(id) {
            None => return Err(PlanError::NotFound),
            Some(stored) => stored.is_stale(current_fingerprint, now),
        };
        if stale {
            return Err(PlanError::Stale);
        }
        Ok(self.plans.remove(id).expect("plan checked above").plan)
    }

    /// Remove plans whose 10-minute window has elapsed.
    pub fn purge_expired(&mut self, now: SystemTime) -> usize {
        let before = self.plans.len();
        self.plans.retain(|_, p| !p.is_expired(now));
        before - self.plans.len()
    }
}

pub fn unix_seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(now: SystemTime, fingerprint: &str) -> StoredPlan {
        StoredPlan::new(
            "format-disk",
            "/dev/disk/by-id/ata-TEST",
            vec![PlanStep {
                description: "wipe signature".into(),
                operation: "wipefs".into(),
            }],
            "all data on the target will be lost",
            fingerprint,
            now,
        )
    }

    #[test]
    fn plan_expires_after_ten_minutes() {
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let stored = sample(now, "fp-1");
        assert_eq!(stored.plan.expires_at - stored.plan.created_at, 600);
        assert!(!stored.is_expired(now + Duration::from_secs(599)));
        assert!(stored.is_expired(now + Duration::from_secs(600)));
        assert!(stored.is_expired(now + Duration::from_secs(601)));
    }

    #[test]
    fn plan_detects_fingerprint_staleness() {
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let mut store = PlanStore::new();
        let plan = store.create(sample(now, "serial-AAA"));
        assert_eq!(
            store.take(&plan.id, "serial-AAA", now + Duration::from_secs(60)),
            Ok(plan.clone())
        );
        // Consumed plans cannot be replayed.
        assert_eq!(
            store.take(&plan.id, "serial-AAA", now),
            Err(PlanError::NotFound)
        );
    }

    #[test]
    fn changed_resource_makes_plan_stale() {
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let mut store = PlanStore::new();
        let plan = store.create(sample(now, "serial-AAA"));
        assert_eq!(
            store.take(&plan.id, "serial-BBB", now + Duration::from_secs(30)),
            Err(PlanError::Stale)
        );
        // Not consumed; still valid if resources somehow revert.
        assert!(store.get(&plan.id).is_some());
    }

    #[test]
    fn purge_removes_expired_plans_only() {
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let mut store = PlanStore::new();
        store.create(sample(now, "a"));
        store.create(sample(now + Duration::from_secs(500), "b"));
        assert_eq!(store.purge_expired(now + Duration::from_secs(601)), 1);
        assert_eq!(store.plans.len(), 1);
    }
}
