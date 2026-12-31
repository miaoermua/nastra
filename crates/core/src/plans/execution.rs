//! Revalidate → Execute → Observe.
//!
//! [`execute_plan`] runs a plan only if it has not expired, the target still
//! matches the fingerprint recorded at plan time, and every precondition still
//! holds. Actions run in order; an action whose effect is already present is
//! skipped, so re-running the same action has no side effects.
//!
//! A failure never rolls back the steps that already succeeded. The failed
//! result lists what completed, and [`ExecutionResult::pending_compensations`]
//! builds an explicit compensation list that the caller may turn into a new
//! plan.

use chrono::{DateTime, Utc};
use nastra_protocol::PlanStatus;
use serde::{Deserialize, Serialize};
use std::future::Future;
use std::pin::Pin;
use thiserror::Error;
use uuid::Uuid;

use super::expiration::is_expired;
use super::model::{
    Compensation, ObservedResource, OperationPlan, PlannedAction, Precondition, ResourceIdentity,
    ServiceState,
};
use super::validation::{revalidate, validate_plan};

/// Boxed future used by [`SystemExecutor`] so the trait stays object-safe.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Failure reported by an executor implementation (probe or action).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{0}")]
pub struct SystemError(pub String);

impl SystemError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

/// Boundary between plan logic and the system.
///
/// `nastra-core` never spawns processes itself: every probe and every action
/// goes through this trait, implemented by the system crate (which is the
/// only layer allowed to run `Command::new`). All methods are async and take
/// `&self`; implementations must be safe to call repeatedly.
pub trait SystemExecutor: Send + Sync {
    /// Re-probe a resource by its stable identity. `Ok(None)` means the
    /// resource no longer exists.
    fn probe_resource<'a>(
        &'a self,
        identity: &'a ResourceIdentity,
    ) -> BoxFuture<'a, Result<Option<ObservedResource>, SystemError>>;

    /// Runtime probe for a namespaced capability name such as
    /// `storage.btrfs` (installed software is not enough).
    fn capability_available<'a>(
        &'a self,
        name: &'a str,
    ) -> BoxFuture<'a, Result<bool, SystemError>>;

    /// Current state of a systemd service.
    fn service_state<'a>(
        &'a self,
        name: &'a str,
    ) -> BoxFuture<'a, Result<ServiceState, SystemError>>;

    /// Free bytes available for the target resource.
    fn available_space<'a>(
        &'a self,
        identity: &'a ResourceIdentity,
    ) -> BoxFuture<'a, Result<u64, SystemError>>;

    /// True when the action's effect is already present. The runner skips
    /// such actions without calling [`SystemExecutor::execute_action`].
    fn is_applied<'a>(
        &'a self,
        action: &'a PlannedAction,
    ) -> BoxFuture<'a, Result<bool, SystemError>>;

    /// Run one action and return its output. Implementations must be
    /// idempotent and must never apply compensations on their own.
    fn execute_action<'a>(
        &'a self,
        action: &'a PlannedAction,
    ) -> BoxFuture<'a, Result<String, SystemError>>;
}

/// Failure reported by a [`PlanRecorder`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("plan persistence failed: {0}")]
pub struct PlanRecordError(pub String);

impl PlanRecordError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

/// Persistence hook for plan rows and execution history.
///
/// The Turso repository lives in the db module; core only depends on this
/// boundary so plan logic stays testable without a database.
pub trait PlanRecorder {
    /// Upsert the plan row with its current status.
    fn save_plan<'a>(
        &'a self,
        plan: &'a OperationPlan,
    ) -> BoxFuture<'a, Result<(), PlanRecordError>>;

    /// Store the terminal result (historical record) for the plan.
    fn save_result<'a>(
        &'a self,
        plan: &'a OperationPlan,
        result: &'a ExecutionResult,
    ) -> BoxFuture<'a, Result<(), PlanRecordError>>;
}

/// Why a plan could not be executed.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PlanExecutionError {
    #[error("plan expired at {expires_at}")]
    Expired { expires_at: DateTime<Utc> },
    #[error("plan cannot run in status {status:?}")]
    InvalidStatus { status: PlanStatus },
    #[error("plan is invalid: {0}")]
    InvalidPlan(String),
    #[error("target resource `{}` no longer exists", identity.stable_id)]
    TargetMissing { identity: ResourceIdentity },
    #[error("target resource changed: expected fingerprint `{expected}`, observed `{observed}`")]
    ResourceChanged { expected: String, observed: String },
    #[error("precondition failed: {detail}")]
    PreconditionFailed {
        precondition: Precondition,
        detail: String,
    },
    #[error("system {step} step failed: {detail}")]
    System { step: &'static str, detail: String },
    #[error("action `{operation}` failed: {message}")]
    ActionFailed {
        operation: String,
        message: String,
        result: Box<ExecutionResult>,
    },
    #[error(transparent)]
    Record(#[from] PlanRecordError),
}

/// Outcome of one planned action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionOutcome {
    /// Index into [`OperationPlan::actions`].
    pub action_index: usize,
    pub operation: String,
    pub description: String,
    pub output: String,
    /// True when the executor reported the effect was already present and the
    /// action was skipped.
    pub already_applied: bool,
}

/// Historical execution record stored after a run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionResult {
    pub plan_id: Uuid,
    pub status: PlanStatus,
    pub started_at: DateTime<Utc>,
    pub finished_at: DateTime<Utc>,
    /// Outcomes in execution order; on failure the last entry is missing for
    /// the action that failed.
    pub outcomes: Vec<ActionOutcome>,
    /// Post-execution observation of the target (Observe step).
    pub observed: Option<ObservedResource>,
}

impl ExecutionResult {
    /// Compensations for the actions that completed, newest first.
    ///
    /// Nothing here is applied automatically: after a failure the completed
    /// steps stay in place and this list is the explicit input for a separate
    /// compensation plan.
    pub fn pending_compensations(&self, plan: &OperationPlan) -> Vec<Compensation> {
        self.outcomes
            .iter()
            .rev()
            .filter_map(|outcome| plan.actions.get(outcome.action_index))
            .filter_map(|action| action.compensation.clone())
            .collect()
    }
}

/// Execute a plan against the system, using the wall clock for expiry checks.
pub async fn execute_plan(
    plan: OperationPlan,
    system: &dyn SystemExecutor,
) -> Result<ExecutionResult, PlanExecutionError> {
    execute_plan_with(plan, system, None, Utc::now()).await
}

/// Execute a plan with an explicit clock and optional recorder.
///
/// The clock is a parameter so expiry can be tested deterministically.
pub async fn execute_plan_with(
    plan: OperationPlan,
    system: &dyn SystemExecutor,
    recorder: Option<&dyn PlanRecorder>,
    now: DateTime<Utc>,
) -> Result<ExecutionResult, PlanExecutionError> {
    // 1. Expiration check before anything touches the system.
    if is_expired(&plan, now) {
        return Err(PlanExecutionError::Expired {
            expires_at: plan.expires_at,
        });
    }
    if !matches!(plan.status, PlanStatus::Draft | PlanStatus::Ready) {
        return Err(PlanExecutionError::InvalidStatus {
            status: plan.status,
        });
    }
    validate_plan(&plan).map_err(|err| PlanExecutionError::InvalidPlan(err.to_string()))?;

    // 2–3. Revalidate: re-probe the target, verify fingerprint and preconditions.
    let _revalidation = revalidate(&plan, system, now).await?;

    let mut plan = plan;
    let started_at = now;

    // 4. Mark executing.
    plan.status = PlanStatus::Executing;
    if let Some(recorder) = recorder {
        recorder.save_plan(&plan).await?;
    }

    // 5. Run actions in order, skipping effects that are already present.
    let mut outcomes = Vec::with_capacity(plan.actions.len());
    for (action_index, action) in plan.actions.iter().enumerate() {
        let applied =
            system
                .is_applied(action)
                .await
                .map_err(|err| PlanExecutionError::System {
                    step: "is_applied",
                    detail: err.to_string(),
                })?;
        if applied {
            outcomes.push(ActionOutcome {
                action_index,
                operation: action.operation.clone(),
                description: action.description.clone(),
                output: String::new(),
                already_applied: true,
            });
            continue;
        }
        match system.execute_action(action).await {
            Ok(output) => outcomes.push(ActionOutcome {
                action_index,
                operation: action.operation.clone(),
                description: action.description.clone(),
                output,
                already_applied: false,
            }),
            Err(err) => {
                // No automatic rollback: completed steps stay in place and are
                // recorded so the caller can build an explicit compensation plan.
                plan.status = PlanStatus::Failed;
                let result = ExecutionResult {
                    plan_id: plan.id,
                    status: PlanStatus::Failed,
                    started_at,
                    finished_at: now,
                    outcomes,
                    observed: None,
                };
                if let Some(recorder) = recorder {
                    recorder.save_result(&plan, &result).await?;
                }
                return Err(PlanExecutionError::ActionFailed {
                    operation: action.operation.clone(),
                    message: err.to_string(),
                    result: Box::new(result),
                });
            }
        }
    }

    // 6. Observe the system after execution.
    let observed =
        system
            .probe_resource(&plan.target)
            .await
            .map_err(|err| PlanExecutionError::System {
                step: "observe",
                detail: err.to_string(),
            })?;
    plan.status = PlanStatus::Completed;

    let result = ExecutionResult {
        plan_id: plan.id,
        status: PlanStatus::Completed,
        started_at,
        finished_at: now,
        outcomes,
        observed,
    };

    // 7. Persist the historical record.
    if let Some(recorder) = recorder {
        recorder.save_plan(&plan).await?;
        recorder.save_result(&plan, &result).await?;
    }

    Ok(result)
}
