//! OS-independent logic for Nastra: manifests, capability names, plans, jobs,
//! and accounts. No distribution or package-manager names belong in this crate.

pub mod auth;
pub mod db;
pub mod jobs;
pub mod rbac;

pub mod plan;
pub mod plans;

pub use auth::{AuthError, LoginLimiter, User, UserStore, hash_password, verify_password};
pub use jobs::JobQueue;
// Manifests live in the module SDK (docs/architecture.md); re-exported so
// core consumers and module tooling use one path.
pub use nastra_module_sdk::{
    Condition, Manifest, ManifestError, Window, is_capability_name, is_kebab_id, load_registry,
};
pub use plan::{PLAN_TTL, PlanError, PlanStore, StoredPlan};
