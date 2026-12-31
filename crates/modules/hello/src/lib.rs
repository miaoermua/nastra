//! Library surface of `nastra-module-hello`.
//!
//! [`serve`] is the whole module: an axum router with three endpoints bound
//! to one Unix socket, one hyper connection per accepted stream. The binary
//! is a thin wrapper; tests of the core proxy call `serve` in-process so the
//! full HTTP chain is exercised without spawning a second binary.

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use std::path::PathBuf;

#[derive(serde::Deserialize)]
struct Echo {
    text: Option<String>,
}

#[derive(Clone)]
struct Meta {
    started_at: u64,
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

async fn info(State(meta): State<Meta>) -> Response {
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "id": "hello",
            "version": env!("CARGO_PKG_VERSION"),
            "api_version": 1,
            "started_at": meta.started_at,
        })),
    )
        .into_response()
}

async fn time() -> Response {
    (
        StatusCode::OK,
        Json(serde_json::json!({ "unix_time": now() })),
    )
        .into_response()
}

async fn echo(Query(q): Query<Echo>) -> Response {
    (
        StatusCode::OK,
        Json(serde_json::json!({ "echo": q.text.unwrap_or_default() })),
    )
        .into_response()
}

/// The module's router, shared by the binary and the proxy end-to-end test.
pub fn router() -> Router {
    Router::new()
        .route("/info", get(info))
        .route("/time", get(time))
        .route("/echo", get(echo))
        .with_state(Meta { started_at: now() })
}

/// Bind `sock` and serve [`router`] until the task is cancelled. Removes a
/// stale socket first and creates the parent directory.
pub async fn serve(sock: PathBuf) -> std::io::Result<()> {
    if sock.exists() {
        std::fs::remove_file(&sock)?;
    }
    if let Some(parent) = sock.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let listener = tokio::net::UnixListener::bind(&sock)?;
    tracing::info!(path = %sock.display(), "hello module listening");

    loop {
        let (stream, _addr) = match listener.accept().await {
            Ok(pair) => pair,
            Err(e) => {
                tracing::warn!(error = %e, "accept failed");
                continue;
            }
        };
        let app = router();
        tokio::spawn(async move {
            let io = hyper_util::rt::TokioIo::new(stream);
            if let Err(e) = hyper::server::conn::http1::Builder::new()
                .serve_connection(io, TowerService(app))
                .await
            {
                tracing::warn!(error = %e, "connection failed");
            }
        });
    }
}

/// Bridge axum's `tower::Service` into hyper's service trait.
struct TowerService(Router);

impl hyper::service::Service<hyper::Request<hyper::body::Incoming>> for TowerService {
    type Response = axum::response::Response;
    type Error = std::convert::Infallible;
    type Future = std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Self::Response, Self::Error>> + Send>,
    >;

    fn call(&self, request: hyper::Request<hyper::body::Incoming>) -> Self::Future {
        let mut app = self.0.clone();
        Box::pin(async move {
            use tower::Service as _;
            Ok(app.call(request).await.expect("infallible"))
        })
    }
}
