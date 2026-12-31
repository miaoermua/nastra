//! OS-independent logic for Nastra: manifests, capability names, plans, jobs,
//! and accounts. No distribution or package-manager names belong in this crate.

pub mod auth;
pub mod db;
pub mod jobs;
pub mod manifest;

pub use manifest::is_kebab_id;
pub mod plan;
pub mod plans;

pub use auth::{AuthError, LoginLimiter, User, UserStore, hash_password, verify_password};
pub use jobs::JobQueue;
pub use manifest::{Condition, Manifest, ManifestError, Window, is_capability_name, load_registry};
pub use plan::{PLAN_TTL, PlanError, PlanStore, StoredPlan};
