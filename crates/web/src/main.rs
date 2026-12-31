//! `nastra-web` entry point.

use axum::Router;
use nastra_web::router;
use nastra_web::state::AppState;
use tracing::info;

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

    let addr = std::env::var("NASTRA_WEB_ADDR")
        .unwrap_or_else(|_| "127.0.0.1:8080".into())
        .parse::<std::net::SocketAddr>()
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    info!(%addr, "nastra-web listening");
    let app: Router = router(state);
    axum::serve(listener, app).await
}
