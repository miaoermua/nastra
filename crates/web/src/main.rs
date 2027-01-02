//! `nastra-web` entry point.

use axum::Router;
use nastra_core::db;
use nastra_web::config::{self, DEFAULT_CONFIG_PATH};
use nastra_web::router;
use nastra_web::state::AppState;
use std::net::SocketAddr;
use std::path::Path;
use std::time::SystemTime;
use tracing::{info, warn};

/// Plug the database file into `NASTRA_DB_PATH` when set (development and
/// tests); otherwise use `/var/lib/nastra/nastra.db` from `docs/config.md`.
fn database_path() -> std::path::PathBuf {
    std::env::var_os("NASTRA_DB_PATH")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(db::DEFAULT_DB_PATH))
}

fn to_io_error(e: impl std::fmt::Display) -> std::io::Error {
    std::io::Error::other(e.to_string())
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "nastra_web=info".into()),
        )
        .init();

    // Open the database, backing up an existing file before migration
    // (docs/dependencies.md).
    let db_path = database_path();
    let data_dir = db_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    let now = SystemTime::now();
    let (db, outcome) = db::open_and_migrate(&db_path, &data_dir, now)
        .await
        .map_err(to_io_error)?;
    if let Some(backup) = &outcome.backup {
        info!(path = %backup.display(), "pre-migration backup written");
    }
    info!(
        path = %db_path.display(),
        applied = ?outcome.applied,
        "database ready"
    );
    let state = AppState::open(db).await.map_err(to_io_error)?;
    // Auto-backup (docs/features.md): a background task checks every half
    // minute whether the configured local time has been reached and today's
    // daily backup is still missing. Its first check runs right away, so a
    // backup missed while the process was down is taken on startup.
    nastra_web::backup_schedule::spawn_backup_scheduler(state.clone());
    // Warm today's Bing daily wallpaper cache and refresh it every day at
    // 04:00 local time (docs/design.md "壁纸与桌面装饰").
    nastra_web::wallpaper::spawn_daily_refresh(state.wallpaper.clone());
    // Disk standby (B9) runs inside nastra-agent: web pushes the policy
    // through the agent socket whenever it changes; there is no watcher task
    // in this process.
    // Watch SMART health and report disk problems through notifications
    // (docs/api.md "通知" / "电源管理").
    nastra_web::disk_health::spawn_smart_monitor(state.clone());
    // First-boot initialization code goes to the local log, never to a default
    // password (docs/security.md).
    let has_users = state.db.count_users().await.map(|n| n > 0).unwrap_or(false);
    if has_users {
        info!("accounts exist; first-boot initialization code not needed");
    } else {
        info!(init_code = %state.current_init_code(), "first-boot initialization code");
    }

    // Precedence per docs/config.md: environment overrides, then
    // /etc/nastra/nastra.toml, then the built-in defaults (HTTP 8088,
    // HTTPS 8443).
    let http_env = std::env::var(config::LISTEN_ENV).ok();
    let https_env = std::env::var(config::HTTPS_LISTEN_ENV).ok();
    let server_config = config::resolve_server_config(
        Path::new(DEFAULT_CONFIG_PATH),
        http_env.as_deref(),
        https_env.as_deref(),
    );
    if let Some(warning) = &server_config.warning {
        warn!("{warning}");
    }
    state.tls.set_endpoints(nastra_web::tls::Endpoints {
        http_listen: server_config.http_listen.clone(),
        https_listen: server_config.https_listen.clone(),
    });

    // Certificates: ensure the device CA + leaf (or validate an imported
    // pair) and load the active identity into the resolver before any
    // listener starts.
    match state.tls.bootstrap_certs() {
        Ok(Some(info)) => info!(
            source = %info.source,
            domain = %info.domain,
            expires_at = info.expires_at,
            days_left = info.days_left,
            "tls certificate ready"
        ),
        Ok(None) => warn!("no TLS certificate available; HTTPS listener stays idle"),
        Err(error) => warn!(%error, "tls certificate bootstrap failed"),
    }

    let addr = server_config
        .http_listen
        .parse::<SocketAddr>()
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    info!(%addr, "nastra-web HTTP listening");
    let app: Router = router(state.clone());
    // Let the TLS manager own the HTTPS / redirect listeners so settings can
    // toggle them at runtime; the plain HTTP listener stays on the main task.
    state.tls.install_app(app.clone());
    state.tls.reconcile().await;
    nastra_web::tls::spawn_cert_maintenance(state);
    axum::serve(listener, app).await
}
