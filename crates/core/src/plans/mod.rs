//! Dangerous-operation plans: model, validation, expiration and execution.
//!
//! A plan is always bound to a stable resource identity, expires after
//! [`expiration::PLAN_TTL`], is revalidated before it runs, and executes
//! idempotent actions through [`execution::SystemExecutor`]. Failures never
//! roll back completed steps automatically.

pub mod execution;
pub mod expiration;
pub mod model;
pub mod validation;

#[cfg(test)]
mod tests;

pub use execution::{
    ActionOutcome, BoxFuture, ExecutionResult, PlanExecutionError, PlanRecordError, PlanRecorder,
    SystemError, SystemExecutor, execute_plan, execute_plan_with,
};
pub use expiration::{PLAN_TTL, expire_if_due, expires_at_from, is_expired, purge_expired};
pub use model::{
    ActionRisk, Compensation, ObservedResource, OperationPlan, PlannedAction, Precondition,
    ResourceIdentity, ResourceKind, ServiceState,
};
pub use validation::{
    PlanValidationError, Revalidation, check_executable, revalidate, validate_plan,
};
