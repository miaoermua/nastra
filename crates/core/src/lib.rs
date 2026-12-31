//! OS-independent logic for Nastra: manifests, capability names, plans, jobs,
//! and accounts. No distribution or package-manager names belong in this crate.

pub mod auth;
pub mod db;
pub mod jobs;
pub mod manifest;

pub use manifest::is_kebab_id;
pub mod plan;
pub mod plans;

pub use auth::{hash_password, verify_password, AuthError, LoginLimiter, User, UserStore};
pub use jobs::JobQueue;
pub use manifest::{is_capability_name, load_registry, Condition, Manifest, ManifestError, Window};
pub use plan::{PlanError, PlanStore, StoredPlan, PLAN_TTL};
