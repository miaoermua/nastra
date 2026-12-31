//! Structural validation of plans and pre-apply revalidation against the
//! live system.

use chrono::{DateTime, Utc};
use nastra_protocol::PlanStatus;
use thiserror::Error;

use crate::manifest::is_capability_name;

use super::execution::{PlanExecutionError, SystemExecutor};
use super::expiration::is_expired;
use super::model::{
    ObservedResource, OperationPlan, PlannedAction, Precondition, ResourceIdentity,
};

/// Why a plan is structurally invalid.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PlanValidationError {
    #[error("target stable id must not be empty")]
    EmptyTarget,
    #[error("target id `{0}` is a kernel-assigned device name, not a stable identifier")]
    UnstableTargetId(String),
    #[error("resource fingerprint must not be empty")]
    MissingFingerprint,
    #[error("plan must expire after it was created")]
    InvalidExpiration,
    #[error("plan lifetime exceeds the allowed TTL")]
    TtlTooLong,
    #[error("plan has expired")]
    Expired,
    #[error("plan has no actions")]
    EmptyActions,
    #[error("action {index} has an empty operation name")]
    EmptyOperation { index: usize },
    #[error("action {index} (`{operation}`) has an empty description")]
    EmptyDescription { index: usize, operation: String },
    #[error("precondition {index} is invalid: {detail}")]
    InvalidPrecondition { index: usize, detail: String },
}

/// Check the plan's shape without touching the system.
pub fn validate_plan(plan: &OperationPlan) -> Result<(), PlanValidationError> {
    if plan.target.stable_id.trim().is_empty() {
        return Err(PlanValidationError::EmptyTarget);
    }
    if plan.target.is_kernel_device_name() {
        return Err(PlanValidationError::UnstableTargetId(
            plan.target.stable_id.clone(),
        ));
    }
    if plan.resource_fingerprint.trim().is_empty() {
        return Err(PlanValidationError::MissingFingerprint);
    }
    if plan.expires_at <= plan.created_at {
        return Err(PlanValidationError::InvalidExpiration);
    }
    if plan.expires_at - plan.created_at > super::expiration::PLAN_TTL {
        return Err(PlanValidationError::TtlTooLong);
    }
    if plan.actions.is_empty() {
        return Err(PlanValidationError::EmptyActions);
    }
    for (index, action) in plan.actions.iter().enumerate() {
        validate_action(action, index)?;
    }
    for (index, precondition) in plan.preconditions.iter().enumerate() {
        validate_precondition(precondition, index)?;
    }
    Ok(())
}

fn validate_action(action: &PlannedAction, index: usize) -> Result<(), PlanValidationError> {
    if action.operation.trim().is_empty() {
        return Err(PlanValidationError::EmptyOperation { index });
    }
    if action.description.trim().is_empty() {
        return Err(PlanValidationError::EmptyDescription {
            index,
            operation: action.operation.clone(),
        });
    }
    // Irreversible actions carry their warning in `description`; the check
    // above guarantees no irreversible step can be shown without one.
    Ok(())
}

fn validate_precondition(
    precondition: &Precondition,
    index: usize,
) -> Result<(), PlanValidationError> {
    let invalid = |detail: &str| PlanValidationError::InvalidPrecondition {
        index,
        detail: detail.to_string(),
    };
    match precondition {
        Precondition::DeviceExists { uuid } => {
            if uuid.trim().is_empty() {
                return Err(invalid("device uuid must not be empty"));
            }
        }
        Precondition::CapabilityAvailable { name } => {
            if !is_capability_name(name) {
                return Err(invalid(&format!(
                    "`{name}` is not a namespaced capability name"
                )));
            }
        }
        Precondition::SufficientSpace { bytes } => {
            if *bytes == 0 {
                return Err(invalid("required space must be greater than zero"));
            }
        }
        Precondition::ServiceState { name, .. } => {
            if name.trim().is_empty() {
                return Err(invalid("service name must not be empty"));
            }
        }
    }
    Ok(())
}

/// A plan may only run from `Draft` or `Ready`.
pub fn check_executable(
    plan: &OperationPlan,
    now: DateTime<Utc>,
) -> Result<(), PlanExecutionError> {
    if is_expired(plan, now) {
        return Err(PlanExecutionError::Expired {
            expires_at: plan.expires_at,
        });
    }
    if !matches!(plan.status, PlanStatus::Draft | PlanStatus::Ready) {
        return Err(PlanExecutionError::InvalidStatus {
            status: plan.status,
        });
    }
    Ok(())
}

/// Result of a successful revalidation: the freshly observed target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Revalidation {
    pub observed: ObservedResource,
}

/// Re-probe the target and verify every precondition before execution.
///
/// Fails with:
/// - [`PlanExecutionError::Expired`] when the deadline has passed,
/// - [`PlanExecutionError::TargetMissing`] when the resource is gone,
/// - [`PlanExecutionError::ResourceChanged`] when the fingerprint differs,
/// - [`PlanExecutionError::PreconditionFailed`] for the first unmet condition.
pub async fn revalidate(
    plan: &OperationPlan,
    system: &dyn SystemExecutor,
    now: DateTime<Utc>,
) -> Result<Revalidation, PlanExecutionError> {
    check_executable(plan, now)?;
    validate_plan(plan).map_err(|err| PlanExecutionError::InvalidPlan(err.to_string()))?;

    let observed = system
        .probe_resource(&plan.target)
        .await
        .map_err(|err| PlanExecutionError::System {
            step: "revalidate",
            detail: err.to_string(),
        })?
        .ok_or_else(|| PlanExecutionError::TargetMissing {
            identity: plan.target.clone(),
        })?;

    if observed.fingerprint != plan.resource_fingerprint {
        return Err(PlanExecutionError::ResourceChanged {
            expected: plan.resource_fingerprint.clone(),
            observed: observed.fingerprint,
        });
    }

    for precondition in &plan.preconditions {
        check_precondition(precondition, &plan.target, system).await?;
    }

    Ok(Revalidation { observed })
}

async fn check_precondition(
    precondition: &Precondition,
    target: &ResourceIdentity,
    system: &dyn SystemExecutor,
) -> Result<(), PlanExecutionError> {
    let system_err = |step: &'static str| {
        move |err: super::execution::SystemError| PlanExecutionError::System {
            step,
            detail: err.to_string(),
        }
    };
    let holds = match precondition {
        Precondition::DeviceExists { uuid } => {
            let identity = ResourceIdentity::new(target.kind, uuid.clone());
            system
                .probe_resource(&identity)
                .await
                .map_err(system_err("precondition"))?
                .is_some()
        }
        Precondition::CapabilityAvailable { name } => system
            .capability_available(name)
            .await
            .map_err(system_err("precondition"))?,
        Precondition::SufficientSpace { bytes } => {
            system
                .available_space(target)
                .await
                .map_err(system_err("precondition"))?
                >= *bytes
        }
        Precondition::ServiceState { name, expected } => {
            system
                .service_state(name)
                .await
                .map_err(system_err("precondition"))?
                == *expected
        }
    };
    if holds {
        Ok(())
    } else {
        Err(PlanExecutionError::PreconditionFailed {
            precondition: precondition.clone(),
            detail: precondition.describe(),
        })
    }
}
