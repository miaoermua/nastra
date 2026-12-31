//! Shared status values for dangerous-operation plans (`docs/api.md`
//! "危险操作", `docs/tasks.md` "计划 plan → apply").

use serde::{Deserialize, Serialize};

/// Lifecycle state of an operation plan.
///
/// `Draft` is a plan still being assembled; `Ready` is a fully validated plan
/// waiting for confirmation; `Expired` and `Invalidated` end a plan that can no
/// longer be applied; `Confirmed` means the user confirmed it and execution is
/// about to start; `Executing`, `Completed` and `Failed` track the apply run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStatus {
    Draft,
    Ready,
    Expired,
    Invalidated,
    Confirmed,
    Executing,
    Completed,
    Failed,
}

impl PlanStatus {
    /// Wire name as used in JSON and the `plans.status` column.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Ready => "ready",
            Self::Expired => "expired",
            Self::Invalidated => "invalidated",
            Self::Confirmed => "confirmed",
            Self::Executing => "executing",
            Self::Completed => "completed",
            Self::Failed => "failed",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_status_wire_names_are_snake_case() {
        for (status, wire) in [
            (PlanStatus::Draft, "draft"),
            (PlanStatus::Ready, "ready"),
            (PlanStatus::Expired, "expired"),
            (PlanStatus::Invalidated, "invalidated"),
            (PlanStatus::Confirmed, "confirmed"),
            (PlanStatus::Executing, "executing"),
            (PlanStatus::Completed, "completed"),
            (PlanStatus::Failed, "failed"),
        ] {
            assert_eq!(
                serde_json::to_value(status).unwrap(),
                serde_json::json!(wire)
            );
            assert_eq!(status.as_str(), wire);
            // Wire names round-trip back to the same variant.
            let parsed: PlanStatus = serde_json::from_value(serde_json::json!(wire)).unwrap();
            assert_eq!(parsed, status);
        }
    }
}
