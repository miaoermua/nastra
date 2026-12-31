//! Nastra module SDK (`docs/architecture.md`): the manifest format and the
//! module interface. Module crates depend on this and on nothing else inside
//! the workspace; `nastra-core` re-exports the manifest types so existing
//! call sites keep compiling.

mod manifest;

pub use manifest::{
    Condition, ExternalSection, ExternalUrls, LocalizedName, Manifest, ManifestError, Window,
    is_capability_name, is_kebab_id, load_registry,
};
