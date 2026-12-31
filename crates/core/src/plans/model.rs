//! Data model for dangerous-operation plans (`docs/api.md` "危险操作",
//! `docs/tasks.md` "计划 plan → apply").
//!
//! A plan is produced before a dangerous operation runs. It is bound to a
//! stable resource identity, carries preconditions that must still hold at
//! apply time, always expires after [`PLAN_TTL`], and marks irreversible
//! actions explicitly so the UI can show the risk before the user confirms.

use chrono::{DateTime, Utc};
use nastra_protocol::PlanStatus;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::expiration::PLAN_TTL;

/// Kind of resource a plan targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceKind {
    Disk,
    Partition,
    RaidArray,
    Service,
    Container,
}

impl ResourceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Disk => "disk",
            Self::Partition => "partition",
            Self::RaidArray => "raid_array",
            Self::Service => "service",
            Self::Container => "container",
        }
    }
}

/// Stable identifier of the affected resource.
///
/// Kernel-assigned names such as `/dev/sda` are not stable across reboots;
/// [`ResourceIdentity::is_kernel_device_name`] flags them so validation can
/// reject them. Use UUIDs, WWNs, `/dev/disk/by-id/...` paths or systemd unit
/// names instead.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ResourceIdentity {
    pub kind: ResourceKind,
    /// UUID / WWN / systemd unit name.
    pub stable_id: String,
}

impl ResourceIdentity {
    pub fn new(kind: ResourceKind, stable_id: impl Into<String>) -> Self {
        Self {
            kind,
            stable_id: stable_id.into(),
        }
    }

    /// True when `stable_id` is a kernel-assigned device name rather than a
    /// stable identifier.
    pub fn is_kernel_device_name(&self) -> bool {
        const KERNEL_PREFIXES: &[&str] = &[
            "/dev/sd",
            "/dev/vd",
            "/dev/hd",
            "/dev/xvd",
            "/dev/nvme",
            "/dev/mmcblk",
            "/dev/dm-",
            "/dev/md",
        ];
        KERNEL_PREFIXES
            .iter()
            .any(|prefix| self.stable_id.starts_with(prefix))
    }
}

/// Observed run state of a systemd service.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceState {
    Active,
    Inactive,
    Failed,
}

/// State of a system resource probed through [`super::execution::SystemExecutor`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObservedResource {
    pub identity: ResourceIdentity,
    /// Fingerprint of the current state (serial, partition-table hash, ...).
    /// Revalidation compares it with the plan's fingerprint.
    pub fingerprint: String,
    /// Optional human-readable detail for the UI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// A condition that must hold before the plan may run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Precondition {
    /// The device with this UUID still exists.
    DeviceExists { uuid: String },
    /// The capability is available at runtime (not merely installed).
    CapabilityAvailable { name: String },
    /// At least `bytes` of free space are available for the target.
    SufficientSpace { bytes: u64 },
    /// The named systemd service is in the expected state.
    ServiceState {
        name: String,
        expected: ServiceState,
    },
}

impl Precondition {
    /// Human-readable form used in failure messages.
    pub fn describe(&self) -> String {
        match self {
            Self::DeviceExists { uuid } => format!("device {uuid} must exist"),
            Self::CapabilityAvailable { name } => format!("capability {name} must be available"),
            Self::SufficientSpace { bytes } => {
                format!("at least {bytes} bytes of free space are required")
            }
            Self::ServiceState { name, expected } => {
                format!("service {name} must be {expected:?}")
            }
        }
    }
}

/// Risk class of a single planned action. Marked explicitly at plan time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionRisk {
    /// No lasting state change (probe, refresh, report).
    None,
    /// Can be undone by the action's [`Compensation`].
    Reversible,
    /// Data may be lost permanently; the UI must show a warning before the
    /// plan is confirmed.
    Irreversible,
}

/// Explicit inverse of a reversible action. Never applied automatically: a
/// failed plan leaves completed steps in place, and compensation is a
/// separate, explicit plan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Compensation {
    pub operation: String,
    pub description: String,
    #[serde(default)]
    pub payload: serde_json::Value,
}

impl Compensation {
    pub fn new(operation: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            operation: operation.into(),
            description: description.into(),
            payload: serde_json::Value::Null,
        }
    }
}

/// One step of an operation plan.
///
/// `operation` is the stable name the executor dispatches on; `payload` holds
/// opaque, action-specific parameters. Implementations must treat
/// `operation` as the idempotency key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlannedAction {
    pub operation: String,
    pub description: String,
    #[serde(default)]
    pub payload: serde_json::Value,
    /// Risk marker; irreversible actions must be visible before confirmation.
    pub risk: ActionRisk,
    /// Optional inverse used to build an explicit compensation plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compensation: Option<Compensation>,
}

impl PlannedAction {
    /// A plain, risk-free action.
    pub fn new(operation: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            operation: operation.into(),
            description: description.into(),
            payload: serde_json::Value::Null,
            risk: ActionRisk::None,
            compensation: None,
        }
    }

    pub fn with_payload(mut self, payload: serde_json::Value) -> Self {
        self.payload = payload;
        self
    }

    pub fn with_risk(mut self, risk: ActionRisk) -> Self {
        self.risk = risk;
        self
    }

    pub fn with_compensation(mut self, compensation: Compensation) -> Self {
        self.compensation = Some(compensation);
        self
    }

    pub fn is_irreversible(&self) -> bool {
        self.risk == ActionRisk::Irreversible
    }
}

/// A dangerous operation described before it is applied.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OperationPlan {
    pub id: Uuid,
    pub created_at: DateTime<Utc>,
    /// Mandatory deadline; a plan without a future expiration is invalid.
    pub expires_at: DateTime<Utc>,
    /// Stable identity of the affected resource.
    pub target: ResourceIdentity,
    /// Fingerprint of the target at plan time; revalidation must match it.
    pub resource_fingerprint: String,
    /// Conditions checked again before execution.
    pub preconditions: Vec<Precondition>,
    pub actions: Vec<PlannedAction>,
    pub status: PlanStatus,
}

impl OperationPlan {
    /// Build a draft plan valid for [`PLAN_TTL`] from `created_at`.
    /// Call [`super::validation::validate_plan`] (or [`OperationPlan::mark_ready`])
    /// before exposing it as `Ready`.
    pub fn new(
        target: ResourceIdentity,
        resource_fingerprint: impl Into<String>,
        preconditions: Vec<Precondition>,
        actions: Vec<PlannedAction>,
        created_at: DateTime<Utc>,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            created_at,
            expires_at: created_at + PLAN_TTL,
            target,
            resource_fingerprint: resource_fingerprint.into(),
            preconditions,
            actions,
            status: PlanStatus::Draft,
        }
    }

    pub fn with_id(mut self, id: Uuid) -> Self {
        self.id = id;
        self
    }

    pub fn with_expires_at(mut self, expires_at: DateTime<Utc>) -> Self {
        self.expires_at = expires_at;
        self
    }

    /// Validate the plan and promote it to [`PlanStatus::Ready`].
    pub fn mark_ready(
        &mut self,
        now: DateTime<Utc>,
    ) -> Result<(), super::validation::PlanValidationError> {
        super::validation::validate_plan(self)?;
        if super::expiration::is_expired(self, now) {
            return Err(super::validation::PlanValidationError::Expired);
        }
        self.status = PlanStatus::Ready;
        Ok(())
    }

    /// Actions marked irreversible, in plan order.
    pub fn irreversible_actions(&self) -> Vec<&PlannedAction> {
        self.actions
            .iter()
            .filter(|a| a.is_irreversible())
            .collect()
    }

    pub fn has_irreversible_actions(&self) -> bool {
        self.actions.iter().any(PlannedAction::is_irreversible)
    }
}
