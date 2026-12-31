//! `nastra-web` entry point.

use axum::Router;
use nastra_web::config::{self, DEFAULT_CONFIG_PATH};
use nastra_web::router;
use nastra_web::state::AppState;
use std::net::SocketAddr;
use std::path::Path;
use tracing::{info, warn};

#[tokio::main]
async fn main() -> std::io::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "nastra_web=info".into()),
        )
        .init();

    let state = AppState::new();
    // First-boot initialization code goes to the local log, never to a default
    // password (docs/security.md).
    info!(init_code = %state.init_code, "first-boot initialization code");

    // Precedence per docs/config.md: NASTRA_WEB_ADDR env override, then
    // server.listen from /etc/nastra/nastra.toml, then 0.0.0.0:8443.
    let env_override = std::env::var(config::LISTEN_ENV).ok();
    let (listen, warning) =
        config::resolve_listen(Path::new(DEFAULT_CONFIG_PATH), env_override.as_deref());
    if let Some(warning) = warning {
        warn!("{warning}");
    }
    let addr = listen
        .parse::<SocketAddr>()
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    info!(%addr, "nastra-web listening");
    let app: Router = router(state);
    axum::serve(listener, app).await
}
