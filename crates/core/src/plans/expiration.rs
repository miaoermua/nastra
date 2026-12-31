//! TTL and automatic expiration for operation plans.
//!
//! Every plan must expire (`docs/api.md`: 10 minutes). Expired plans are
//! rejected before execution and swept to [`PlanStatus::Expired`] by
//! [`purge_expired`].

use chrono::{DateTime, Duration, Utc};
use nastra_protocol::PlanStatus;

use super::model::OperationPlan;

/// Plans are valid for 10 minutes from creation.
pub const PLAN_TTL: Duration = Duration::seconds(600);

/// Expiration deadline for a plan created at `created_at`.
pub fn expires_at_from(created_at: DateTime<Utc>) -> DateTime<Utc> {
    created_at + PLAN_TTL
}

/// True when `now` has reached or passed the plan's deadline.
pub fn is_expired(plan: &OperationPlan, now: DateTime<Utc>) -> bool {
    now >= plan.expires_at
}

/// Statuses that can still transition to `Expired`.
///
/// A plan that is already finished (`Completed`, `Failed`, `Expired`,
/// `Invalidated`) keeps its status, and a running plan (`Executing`) is never
/// expired mid-run.
pub fn can_expire(status: PlanStatus) -> bool {
    matches!(
        status,
        PlanStatus::Draft | PlanStatus::Ready | PlanStatus::Confirmed
    )
}

/// Mark a single plan expired when its deadline has passed. Returns `true`
/// when the status changed.
pub fn expire_if_due(plan: &mut OperationPlan, now: DateTime<Utc>) -> bool {
    if is_expired(plan, now) && can_expire(plan.status) {
        plan.status = PlanStatus::Expired;
        true
    } else {
        false
    }
}

/// Sweep a batch of plans and return how many moved to `Expired`.
pub fn purge_expired(plans: &mut [OperationPlan], now: DateTime<Utc>) -> usize {
    let mut expired = 0;
    for plan in plans.iter_mut() {
        if expire_if_due(plan, now) {
            expired += 1;
        }
    }
    expired
}
