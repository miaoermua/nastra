//! `nastra-module-hello`: the out-of-process example module.
//!
//! Serves plain HTTP on `/run/nastra/modules/hello.sock` (override with
//! `NASTRA_MODULE_SOCK`). Core forwards authenticated requests under
//! `/api/v1/modules/hello/proxy/...` here; this process never sees session
//! state and depends on nothing but axum — the minimum a third-party module
//! needs (docs/modules.md "两种运行方式，一套接口").
//!
//! Endpoints (paths as core forwards them):
//! - `GET /info` — module metadata
//! - `GET /time` — host clock as the backend sees it
//! - `GET /echo` — repeats the `text` query parameter

use nastra_module_hello::serve;
use std::path::PathBuf;

/// Socket path override for development hosts.
const SOCK_ENV: &str = "NASTRA_MODULE_SOCK";
/// Default socket per `docs/modules.md`.
const DEFAULT_SOCK: &str = "/run/nastra/modules/hello.sock";

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "nastra_module_hello=info".into()),
        )
        .init();

    // Validate our manifest before binding: a broken manifest must fail the
    // module process, not silently serve (docs/modules.md installation rules).
    if let Some(dir) = std::env::var_os("NASTRA_MODULE_MANIFEST_DIR").map(PathBuf::from)
        && let Err(e) = nastra_module_sdk::Manifest::from_file(dir.join("manifest.toml"))
    {
        tracing::error!(error = %e, "invalid module manifest");
        std::process::exit(2);
    }

    let sock = std::env::var_os(SOCK_ENV)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_SOCK));
    if let Err(e) = serve(sock).await {
        tracing::error!(error = %e, "hello module failed");
        std::process::exit(1);
    }
}
