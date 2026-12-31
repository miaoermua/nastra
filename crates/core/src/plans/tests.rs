use super::execution::{
    BoxFuture, ExecutionResult, PlanExecutionError, PlanRecordError, PlanRecorder, SystemError,
    SystemExecutor, execute_plan_with,
};
use super::expiration::{PLAN_TTL, is_expired, purge_expired};
use super::model::{
    ActionRisk, Compensation, ObservedResource, OperationPlan, PlannedAction, Precondition,
    ResourceIdentity, ResourceKind, ServiceState,
};
use super::validation::{PlanValidationError, revalidate, validate_plan};
use chrono::{DateTime, Duration, Utc};
use nastra_protocol::PlanStatus;
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

const FINGERPRINT: &str = "serial-AAA";
const STABLE_ID: &str = "wwn-0x5000c500a1b2c3d4";

fn base_time() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-01-01T00:00:00Z")
        .unwrap()
        .with_timezone(&Utc)
}

fn target() -> ResourceIdentity {
    ResourceIdentity::new(ResourceKind::Disk, STABLE_ID)
}

#[derive(Default)]
struct FakeState {
    resources: HashMap<String, ObservedResource>,
    capabilities: HashMap<String, bool>,
    services: HashMap<String, ServiceState>,
    free_space: u64,
    /// Operations whose effect is already present.
    applied: HashSet<String>,
    /// Operations passed to `execute_action`, in order.
    executed: Vec<String>,
    /// Operations that fail when executed.
    failing: HashSet<String>,
    probe_calls: usize,
}

struct FakeSystem {
    state: Mutex<FakeState>,
}

impl FakeSystem {
    fn with_target() -> Self {
        let mut state = FakeState::default();
        state.resources.insert(
            STABLE_ID.to_string(),
            ObservedResource {
                identity: target(),
                fingerprint: FINGERPRINT.to_string(),
                detail: None,
            },
        );
        state.free_space = 10 * 1024 * 1024 * 1024;
        Self {
            state: Mutex::new(state),
        }
    }

    fn probe_calls(&self) -> usize {
        self.state.lock().unwrap().probe_calls
    }

    fn executed(&self) -> Vec<String> {
        self.state.lock().unwrap().executed.clone()
    }
}

impl SystemExecutor for FakeSystem {
    fn probe_resource<'a>(
        &'a self,
        identity: &'a ResourceIdentity,
    ) -> BoxFuture<'a, Result<Option<ObservedResource>, SystemError>> {
        Box::pin(async move {
            let mut state = self.state.lock().unwrap();
            state.probe_calls += 1;
            Ok(state.resources.get(&identity.stable_id).cloned())
        })
    }

    fn capability_available<'a>(
        &'a self,
        name: &'a str,
    ) -> BoxFuture<'a, Result<bool, SystemError>> {
        Box::pin(async move {
            let state = self.state.lock().unwrap();
            Ok(state.capabilities.get(name).copied().unwrap_or(false))
        })
    }

    fn service_state<'a>(
        &'a self,
        name: &'a str,
    ) -> BoxFuture<'a, Result<ServiceState, SystemError>> {
        Box::pin(async move {
            let state = self.state.lock().unwrap();
            Ok(state
                .services
                .get(name)
                .copied()
                .unwrap_or(ServiceState::Inactive))
        })
    }

    fn available_space<'a>(
        &'a self,
        _identity: &'a ResourceIdentity,
    ) -> BoxFuture<'a, Result<u64, SystemError>> {
        Box::pin(async move { Ok(self.state.lock().unwrap().free_space) })
    }

    fn is_applied<'a>(
        &'a self,
        action: &'a PlannedAction,
    ) -> BoxFuture<'a, Result<bool, SystemError>> {
        Box::pin(async move {
            Ok(self
                .state
                .lock()
                .unwrap()
                .applied
                .contains(&action.operation))
        })
    }

    fn execute_action<'a>(
        &'a self,
        action: &'a PlannedAction,
    ) -> BoxFuture<'a, Result<String, SystemError>> {
        Box::pin(async move {
            let mut state = self.state.lock().unwrap();
            state.executed.push(action.operation.clone());
            if state.failing.contains(&action.operation) {
                return Err(SystemError::new(format!("{} failed", action.operation)));
            }
            state.applied.insert(action.operation.clone());
            Ok(format!("ran {}", action.operation))
        })
    }
}

#[derive(Default)]
struct RecordingStore {
    plan_statuses: Mutex<Vec<PlanStatus>>,
    results: Mutex<Vec<ExecutionResult>>,
}

impl PlanRecorder for RecordingStore {
    fn save_plan<'a>(
        &'a self,
        plan: &'a OperationPlan,
    ) -> BoxFuture<'a, Result<(), PlanRecordError>> {
        Box::pin(async move {
            self.plan_statuses.lock().unwrap().push(plan.status);
            Ok(())
        })
    }

    fn save_result<'a>(
        &'a self,
        _plan: &'a OperationPlan,
        result: &'a ExecutionResult,
    ) -> BoxFuture<'a, Result<(), PlanRecordError>> {
        Box::pin(async move {
            self.results.lock().unwrap().push(result.clone());
            Ok(())
        })
    }
}

fn action(name: &str) -> PlannedAction {
    PlannedAction::new(name, format!("run {name}"))
}

fn plan_with(created_at: DateTime<Utc>, actions: Vec<PlannedAction>) -> OperationPlan {
    OperationPlan::new(target(), FINGERPRINT, vec![], actions, created_at)
}

fn valid_plan(created_at: DateTime<Utc>) -> OperationPlan {
    plan_with(created_at, vec![action("create-filesystem")])
}

#[tokio::test]
async fn expired_plan_is_rejected_before_any_probe() {
    let system = FakeSystem::with_target();
    let created = base_time();
    let plan = valid_plan(created);
    let after_expiry = created + PLAN_TTL + Duration::seconds(1);

    let err = execute_plan_with(plan, &system, None, after_expiry)
        .await
        .expect_err("expired plan must not execute");
    assert_eq!(
        err,
        PlanExecutionError::Expired {
            expires_at: created + PLAN_TTL
        }
    );
    assert_eq!(
        system.probe_calls(),
        0,
        "expired plan must not touch the system"
    );
    assert!(system.executed().is_empty());
}

#[tokio::test]
async fn plan_is_still_valid_one_second_before_expiry() {
    let system = FakeSystem::with_target();
    let created = base_time();
    let plan = valid_plan(created);
    let just_before = created + PLAN_TTL - Duration::seconds(1);

    let result = execute_plan_with(plan, &system, None, just_before)
        .await
        .expect("unexpired plan executes");
    assert_eq!(result.status, PlanStatus::Completed);
}

#[test]
fn plan_expires_after_ten_minutes() {
    let created = base_time();
    let plan = valid_plan(created);
    assert_eq!(plan.expires_at - plan.created_at, Duration::seconds(600));
    assert!(!is_expired(&plan, created + Duration::seconds(599)));
    assert!(is_expired(&plan, created + Duration::seconds(600)));
    assert!(is_expired(&plan, created + Duration::seconds(601)));
}

#[test]
fn purge_expired_marks_only_open_plans() {
    let created = base_time();
    let due = created + Duration::seconds(601);
    let mut draft = valid_plan(created);
    let mut ready = valid_plan(created);
    ready.status = PlanStatus::Ready;
    let mut completed = valid_plan(created);
    completed.status = PlanStatus::Completed;
    let mut executing = valid_plan(created);
    executing.status = PlanStatus::Executing;
    let fresh = valid_plan(due);

    let mut plans = vec![draft.clone(), ready, completed, executing, fresh];
    assert_eq!(purge_expired(&mut plans, due), 2);
    assert_eq!(plans[0].status, PlanStatus::Expired);
    assert_eq!(plans[1].status, PlanStatus::Expired);
    assert_eq!(plans[2].status, PlanStatus::Completed);
    assert_eq!(plans[3].status, PlanStatus::Executing);
    assert_eq!(plans[4].status, PlanStatus::Draft);

    // A second sweep changes nothing.
    assert_eq!(purge_expired(&mut plans, due), 0);
    // And an already expired plan keeps its status.
    draft.status = PlanStatus::Expired;
    assert_eq!(purge_expired(&mut [draft], due), 0);
}

#[tokio::test]
async fn revalidation_blocks_when_target_disappeared() {
    let system = FakeSystem::with_target();
    system.state.lock().unwrap().resources.clear();
    let created = base_time();
    let plan = valid_plan(created);

    let err = execute_plan_with(plan.clone(), &system, None, created)
        .await
        .expect_err("missing target must block execution");
    assert_eq!(
        err,
        PlanExecutionError::TargetMissing {
            identity: plan.target.clone()
        }
    );
    assert!(system.executed().is_empty());
}

#[tokio::test]
async fn revalidation_blocks_when_fingerprint_changed() {
    let system = FakeSystem::with_target();
    system
        .state
        .lock()
        .unwrap()
        .resources
        .get_mut(STABLE_ID)
        .unwrap()
        .fingerprint = "serial-BBB".into();
    let created = base_time();
    let plan = valid_plan(created);

    let err = execute_plan_with(plan, &system, None, created)
        .await
        .expect_err("changed resource must block execution");
    assert_eq!(
        err,
        PlanExecutionError::ResourceChanged {
            expected: FINGERPRINT.into(),
            observed: "serial-BBB".into()
        }
    );
    assert!(system.executed().is_empty());
}

#[tokio::test]
async fn revalidation_blocks_when_precondition_fails() {
    let created = base_time();

    // Capability missing.
    let system = FakeSystem::with_target();
    let plan = OperationPlan::new(
        target(),
        FINGERPRINT,
        vec![Precondition::CapabilityAvailable {
            name: "storage.btrfs".into(),
        }],
        vec![action("create-filesystem")],
        created,
    );
    let err = revalidate(&plan, &system, created).await.unwrap_err();
    assert!(matches!(err, PlanExecutionError::PreconditionFailed { .. }));

    // Capability present.
    system
        .state
        .lock()
        .unwrap()
        .capabilities
        .insert("storage.btrfs".into(), true);
    assert!(revalidate(&plan, &system, created).await.is_ok());

    // Not enough space.
    let system = FakeSystem::with_target();
    system.state.lock().unwrap().free_space = 1024;
    let plan = OperationPlan::new(
        target(),
        FINGERPRINT,
        vec![Precondition::SufficientSpace { bytes: 2048 }],
        vec![action("extend")],
        created,
    );
    let err = revalidate(&plan, &system, created).await.unwrap_err();
    assert!(matches!(err, PlanExecutionError::PreconditionFailed { .. }));

    // Service in the wrong state.
    let system = FakeSystem::with_target();
    system
        .state
        .lock()
        .unwrap()
        .services
        .insert("docker.service".into(), ServiceState::Inactive);
    let plan = OperationPlan::new(
        target(),
        FINGERPRINT,
        vec![Precondition::ServiceState {
            name: "docker.service".into(),
            expected: ServiceState::Active,
        }],
        vec![action("prepare-pool")],
        created,
    );
    let err = revalidate(&plan, &system, created).await.unwrap_err();
    assert!(matches!(err, PlanExecutionError::PreconditionFailed { .. }));

    // Device precondition: missing device.
    let plan = OperationPlan::new(
        target(),
        FINGERPRINT,
        vec![Precondition::DeviceExists {
            uuid: "other-uuid".into(),
        }],
        vec![action("mirror")],
        created,
    );
    let err = revalidate(&plan, &FakeSystem::with_target(), created)
        .await
        .unwrap_err();
    assert!(matches!(err, PlanExecutionError::PreconditionFailed { .. }));
}

#[tokio::test]
async fn execution_runs_actions_and_records_result() {
    let system = FakeSystem::with_target();
    let store = RecordingStore::default();
    let created = base_time();
    let plan = plan_with(
        created,
        vec![action("wipe-signature"), action("create-filesystem")],
    );

    let result = execute_plan_with(plan, &system, Some(&store), created)
        .await
        .expect("valid plan executes");
    assert_eq!(result.status, PlanStatus::Completed);
    assert_eq!(result.outcomes.len(), 2);
    assert!(result.outcomes.iter().all(|o| !o.already_applied));
    assert_eq!(result.outcomes[1].operation, "create-filesystem");
    assert_eq!(result.observed.as_ref().unwrap().fingerprint, FINGERPRINT);
    assert_eq!(
        system.executed(),
        vec!["wipe-signature", "create-filesystem"]
    );

    assert_eq!(
        *store.plan_statuses.lock().unwrap(),
        vec![PlanStatus::Executing, PlanStatus::Completed]
    );
    assert_eq!(store.results.lock().unwrap().len(), 1);
    assert_eq!(
        store.results.lock().unwrap()[0].status,
        PlanStatus::Completed
    );
}

#[tokio::test]
async fn already_applied_actions_are_skipped_on_rerun() {
    let system = FakeSystem::with_target();
    let created = base_time();

    let first = execute_plan_with(
        plan_with(created, vec![action("create-filesystem")]),
        &system,
        None,
        created,
    )
    .await
    .expect("first run applies the action");
    assert!(!first.outcomes[0].already_applied);
    assert_eq!(system.executed(), vec!["create-filesystem"]);

    // Re-running the same action in a new plan must not call execute_action again.
    let second = execute_plan_with(
        plan_with(created, vec![action("create-filesystem")]),
        &system,
        None,
        created,
    )
    .await
    .expect("rerun succeeds");
    assert_eq!(second.status, PlanStatus::Completed);
    assert!(second.outcomes[0].already_applied);
    assert_eq!(
        system.executed(),
        vec!["create-filesystem"],
        "rerun must not repeat a side effect"
    );
}

#[tokio::test]
async fn failure_does_not_roll_back_completed_actions() {
    let system = FakeSystem::with_target();
    system.state.lock().unwrap().failing.insert("format".into());
    let store = RecordingStore::default();
    let created = base_time();

    let actions = vec![
        action("wipe-signature")
            .with_risk(ActionRisk::Reversible)
            .with_compensation(Compensation::new(
                "restore-signature",
                "write back the old signature",
            )),
        action("format").with_risk(ActionRisk::Irreversible),
    ];
    let plan = plan_with(created, actions);

    let err = execute_plan_with(plan.clone(), &system, Some(&store), created)
        .await
        .expect_err("failing action surfaces as error");
    let PlanExecutionError::ActionFailed {
        operation, result, ..
    } = err
    else {
        panic!("expected ActionFailed");
    };
    assert_eq!(operation, "format");
    assert_eq!(result.status, PlanStatus::Failed);
    assert_eq!(result.outcomes.len(), 1);
    assert_eq!(result.outcomes[0].operation, "wipe-signature");

    // The completed step was not reversed: only the planned actions ran.
    assert_eq!(system.executed(), vec!["wipe-signature", "format"]);
    assert!(
        system
            .state
            .lock()
            .unwrap()
            .applied
            .contains("wipe-signature")
    );

    // Compensation is offered explicitly, never applied automatically.
    let compensations = result.pending_compensations(&plan);
    assert_eq!(compensations.len(), 1);
    assert_eq!(compensations[0].operation, "restore-signature");

    // The failed run is stored as history.
    let results = store.results.lock().unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].status, PlanStatus::Failed);
}

#[test]
fn validation_rejects_unstable_device_names() {
    let created = base_time();
    let mut plan = valid_plan(created);
    plan.target = ResourceIdentity::new(ResourceKind::Disk, "/dev/sda");
    assert_eq!(
        validate_plan(&plan),
        Err(PlanValidationError::UnstableTargetId("/dev/sda".into()))
    );
    assert!(
        !ResourceIdentity::new(ResourceKind::Disk, "/dev/disk/by-id/ata-TEST")
            .is_kernel_device_name()
    );
}

#[test]
fn validation_rejects_malformed_plans() {
    let created = base_time();

    let mut plan = plan_with(created, vec![]);
    assert_eq!(validate_plan(&plan), Err(PlanValidationError::EmptyActions));

    plan = valid_plan(created);
    plan.actions[0].operation = " ".into();
    assert!(matches!(
        validate_plan(&plan),
        Err(PlanValidationError::EmptyOperation { .. })
    ));

    let plan = OperationPlan::new(
        target(),
        FINGERPRINT,
        vec![Precondition::CapabilityAvailable {
            name: "not a capability".into(),
        }],
        vec![action("x")],
        created,
    );
    assert!(matches!(
        validate_plan(&plan),
        Err(PlanValidationError::InvalidPrecondition { .. })
    ));

    // No expiration or an over-long lifetime is rejected.
    let mut plan = valid_plan(created).with_expires_at(created);
    assert_eq!(
        validate_plan(&plan),
        Err(PlanValidationError::InvalidExpiration)
    );
    plan = valid_plan(created).with_expires_at(created + PLAN_TTL + Duration::seconds(1));
    assert_eq!(validate_plan(&plan), Err(PlanValidationError::TtlTooLong));

    // A structurally valid plan can be promoted to Ready.
    let mut plan = valid_plan(created);
    plan.mark_ready(created).unwrap();
    assert_eq!(plan.status, PlanStatus::Ready);
}

#[test]
fn irreversible_actions_are_marked_in_plan() {
    let created = base_time();
    let plan = plan_with(
        created,
        vec![
            action("wipe-signature").with_risk(ActionRisk::Reversible),
            action("format").with_risk(ActionRisk::Irreversible),
        ],
    );
    assert!(plan.has_irreversible_actions());
    let irreversible = plan.irreversible_actions();
    assert_eq!(irreversible.len(), 1);
    assert_eq!(irreversible[0].operation, "format");

    let safe = plan_with(created, vec![action("refresh")]);
    assert!(!safe.has_irreversible_actions());
}
