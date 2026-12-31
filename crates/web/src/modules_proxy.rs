//! Proxy for out-of-process module backends (`docs/modules.md`).
//!
//! A third-party module serves plain HTTP over the Unix socket
//! `/run/nastra/modules/<id>.sock`. Core forwards matching
//! `/api/v1/modules/<id>/proxy/...` requests there after the same auth, CSRF
//! and module-state checks the built-in modules go through — core treats
//! both mounting styles identically and never inspects the payload. Each
//! proxied request opens a fresh Unix stream: module backends are expected
//! to be cheap to connect (systemd socket-activated services start on
//! connect).
//!
//! Development hosts and tests override the socket directory via
//! `NASTRA_MODULE_SOCK_DIR`.

use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, HeaderName, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use axum::Router;
use nastra_protocol::ErrorCode;
use std::path::PathBuf;

use crate::err;
use crate::router::{authorize, authorize_csrf, require_module, PERM_MODULE_PROXY};
use crate::state::AppState;

/// Directory holding per-module Unix sockets (`docs/modules.md`).
pub const MODULE_SOCK_DIR: &str = "/run/nastra/modules";
/// Environment override for the socket directory, read once at startup
/// (development and tests).
pub const MODULE_SOCK_DIR_ENV: &str = "NASTRA_MODULE_SOCK_DIR";

/// Hop-by-hop headers never forwarded in either direction (RFC 7230 6.1).
const STRIPPED_HEADERS: [&str; 4] = ["connection", "keep-alive", "transfer-encoding", "upgrade"];

/// Path of a module's backend socket, if one exists.
fn socket_path(state: &AppState, id: &str) -> Option<PathBuf> {
    // Refuse anything that could traverse (`/`, `..`) before it reaches the
    // filesystem; ids are kebab segments on the route already.
    if id.is_empty() || id.len() > 64 || !nastra_core::is_kebab_id(id) {
        return None;
    }
    let dir = state
        .module_sock_dir
        .clone()
        .unwrap_or_else(|| PathBuf::from(MODULE_SOCK_DIR));
    let path = dir.join(format!("{id}.sock"));
    // Only sockets that actually exist forward; anything else falls through
    // to the normal 404 so a dead module backend looks like a missing route.
    path.exists().then_some(path)
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/modules/{id}/proxy/{*rest}", any(proxy_handler))
        .route("/api/v1/modules/{id}/proxy", any(proxy_handler))
}

/// `ANY /api/v1/modules/{id}/proxy[...]` — forward to the module backend
/// socket. The backend receives the original path and query after the
/// module root (e.g. `/api/v1/modules/hello/proxy/status` forwards
/// `/status`), the original headers minus hop-by-hop ones, and the body.
async fn proxy_handler(
    State(state): State<AppState>,
    Path(path): Path<Vec<String>>,
    request: Request,
) -> Response {
    // `/proxy/{*rest}` matches with two segments; the bare `/proxy` route
    // with one. The module id is first either way.
    let id = path.first().cloned().unwrap_or_default();
    proxy_impl(state, id, request).await
}

async fn proxy_impl(state: AppState, id: String, request: Request) -> Response {
    let method = request.method().clone();
    // Auth: reads use the coarse module permission; state-changing verbs
    // additionally require the CSRF header (same policy as v0.2 routes).
    let is_write = matches!(method.as_str(), "POST" | "PUT" | "PATCH" | "DELETE");
    if is_write {
        if let Err(resp) = authorize_csrf(request.headers(), &state, PERM_MODULE_PROXY).await {
            return resp;
        }
    } else if let Err(resp) = authorize(request.headers(), &state, PERM_MODULE_PROXY).await {
        return resp;
    }
    if let Err(resp) = require_module(&state, &id) {
        return resp;
    }

    let Some(sock) = socket_path(&state, &id) else {
        return err(
            StatusCode::NOT_FOUND,
            ErrorCode::ServiceNotFound,
            format!("module {id} has no backend"),
        );
    };

    // Backend path: everything after the `/proxy` segment, query included.
    let full_path = request
        .uri()
        .path_and_query()
        .map(|pq| pq.as_str())
        .unwrap_or("/");
    let backend_path = match full_path.split_once("/proxy") {
        Some((_, rest)) if !rest.is_empty() => rest.to_string(),
        _ => "/".to_string(),
    };

    let headers = request.headers().clone();
    let body = match axum::body::to_bytes(request.into_body(), 32 * 1024 * 1024).await {
        Ok(bytes) => bytes,
        Err(e) => {
            return err(
                StatusCode::BAD_REQUEST,
                ErrorCode::InvalidRequest,
                format!("proxy body read failed: {e}"),
            )
        }
    };

    match forward(&sock, &backend_path, method, headers, body).await {
        Ok(response) => response,
        Err(message) => {
            tracing::warn!(module = %id, %message, "module backend unreachable");
            err(
                StatusCode::BAD_GATEWAY,
                ErrorCode::Internal,
                "module backend unreachable",
            )
        }
    }
}

/// One full HTTP/1.1 exchange over a fresh Unix stream.
async fn forward(
    sock: &std::path::Path,
    backend_path: &str,
    method: axum::http::Method,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, String> {
    use http_body_util::{BodyExt, Full};

    let mut builder = hyper::Request::builder()
        .method(method)
        .uri(backend_path)
        .header("host", "nastra-module");
    for (name, value) in headers.iter() {
        if STRIPPED_HEADERS.contains(&name.as_str()) || name.as_str() == "host" {
            continue;
        }
        if let (Ok(n), Ok(v)) = (
            hyper::header::HeaderName::from_bytes(name.as_str().as_bytes()),
            hyper::header::HeaderValue::from_bytes(value.as_bytes()),
        ) {
            builder = builder.header(n, v);
        }
    }
    let request = builder
        .body(Full::new(body))
        .map_err(|e| format!("proxy request build failed: {e}"))?;

    let io = tokio::net::UnixStream::connect(sock)
        .await
        .map_err(|e| format!("socket connect: {e}"))?;
    let (mut sender, conn) =
        hyper::client::conn::http1::handshake(hyper_util::rt::TokioIo::new(io))
            .await
            .map_err(|e| format!("http handshake: {e}"))?;
    tokio::spawn(async move {
        let _ = conn.await;
    });
    let response = sender
        .send_request(request)
        .await
        .map_err(|e| format!("backend request: {e}"))?;

    let status = response.status();
    let mut headers_out = HeaderMap::new();
    for (name, value) in response.headers().iter() {
        if STRIPPED_HEADERS.contains(&name.as_str()) {
            continue;
        }
        if let (Ok(n), Ok(v)) = (
            HeaderName::from_bytes(name.as_str().as_bytes()),
            axum::http::HeaderValue::from_bytes(value.as_bytes()),
        ) {
            headers_out.insert(n, v);
        }
    }
    let bytes = BodyExt::collect(response.into_body())
        .await
        .map_err(|e| format!("backend body: {e}"))?
        .to_bytes();
    Ok((status, headers_out, bytes).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{header, Method, Request};
    use tower::ServiceExt;

    /// A minimal HTTP/1.1 module backend listening on a Unix socket: answers
    /// every GET with JSON naming the path it received, proving headers, path
    /// and query survive the proxy.
    async fn spawn_backend(dir: &std::path::Path, id: &str) -> PathBuf {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let sock = dir.join(format!("{id}.sock"));
        let listener = tokio::net::UnixListener::bind(&sock).unwrap();
        let handle = sock.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let reply_path = handle.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]);
                    // Extract the request target from the request line.
                    let target = raw
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .unwrap_or("/")
                        .to_string();
                    let body = format!("{{\"path\":\"{target}\"}}");
                    let response = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                    let _ = stream.flush().await;
                });
                let _ = reply_path;
            }
        });
        sock
    }

    #[allow(clippy::type_complexity)]
    async fn app_with_backend(
        id: &str,
    ) -> (axum::Router, AppState, tempfile::TempDir, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let sock_dir = tempfile::tempdir().unwrap();
        spawn_backend(sock_dir.path(), id).await;

        let db_path = dir.path().join("nastra.db");
        let db = nastra_core::db::Db::open(&db_path).await.unwrap();
        db.migrate().await.unwrap();
        let mut state = AppState::open(db).await.unwrap();
        state.module_sock_dir = Some(sock_dir.path().to_path_buf());
        // Register the module as a manifest-style entry so `require_module`
        // lets the proxy through (production populates this from manifests).
        state.modules.write().unwrap().insert(
            id.to_string(),
            nastra_protocol::ModuleSummary {
                id: id.to_string(),
                version: "0.1.0".into(),
                name: nastra_protocol::LocalizedName {
                    zh: "示例".into(),
                    en: "Hello".into(),
                },
                state: nastra_protocol::ModuleState::Active,
                provider: "external".into(),
                reason: None,
                permissions: vec![],
                providers: vec!["external".into()],
            },
        );
        (crate::router(state.clone()), state, dir, sock_dir)
    }

    async fn login(app: &axum::Router, state: &AppState) -> (String, String) {
        let body = serde_json::json!({
            "username": "admin",
            "password": "correct-horse",
            "init_code": state.init_code,
        });
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/v1/auth/login")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header("x-forwarded-for", "127.0.0.1")
                    .body(Body::from(serde_json::to_vec(&body).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let cookies: Vec<String> = resp
            .headers()
            .get_all(header::SET_COOKIE)
            .iter()
            .flat_map(|v| v.to_str().unwrap().split(", "))
            .map(str::to_string)
            .collect();
        let session = cookies
            .iter()
            .find(|c| c.starts_with(crate::state::SESSION_COOKIE))
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_string();
        let csrf = state
            .session(session.split('=').nth(1).unwrap())
            .await
            .unwrap()
            .unwrap()
            .csrf_token;
        (session, csrf)
    }

    #[tokio::test]
    async fn proxy_forwards_get_to_module_socket() {
        let (app, state, _dir, _sock_dir) = app_with_backend("hello").await;
        let (session, _csrf) = login(&app, &state).await;

        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/api/v1/modules/hello/proxy/status?detail=1")
                    .header(header::COOKIE, &session)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        assert_eq!(
            status,
            StatusCode::OK,
            "body: {}",
            String::from_utf8_lossy(&bytes)
        );
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        // The backend saw the rewritten path and query.
        assert_eq!(json["path"], "/status?detail=1");
    }

    #[tokio::test]
    async fn proxy_requires_auth() {
        let (app, _state, _dir, _sock_dir) = app_with_backend("hello").await;
        let resp = app
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/api/v1/modules/hello/proxy/status")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn proxy_404s_without_socket() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("nastra.db");
        let db = nastra_core::db::Db::open(&db_path).await.unwrap();
        db.migrate().await.unwrap();
        let state = AppState::open(db).await.unwrap();
        let app = crate::router(state.clone());
        let (session, _) = login(&app, &state).await;

        let resp = app
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/api/v1/modules/hello/proxy/status")
                    .header(header::COOKIE, &session)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn proxy_refuses_traversal_ids() {
        // Refusals happen before any filesystem access, so a state without a
        // socket directory is fine here.
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("nastra.db");
        let db = nastra_core::db::Db::open(&db_path).await.unwrap();
        db.migrate().await.unwrap();
        let state = AppState::open(db).await.unwrap();
        assert!(socket_path(&state, "../etc").is_none());
        assert!(socket_path(&state, "").is_none());
        assert!(socket_path(&state, "has/slash").is_none());
    }
}

#[cfg(test)]
mod hello_e2e {
    //! Full-chain proof: manifest discovery finds the example module, the
    //! proxy forwards to the real `nastra-module-hello` router served over
    //! its Unix socket.

    use super::*;
    use axum::body::Body;
    use axum::http::{header, Method, Request};
    use std::path::PathBuf;
    use tower::ServiceExt;

    #[tokio::test]
    async fn full_chain_through_real_module() {
        let dir = tempfile::tempdir().unwrap();
        let sock_dir = tempfile::tempdir().unwrap();
        let sock: PathBuf = sock_dir.path().join("hello.sock");

        // The real module server, in-process on its own task.
        let server_sock = sock.clone();
        tokio::spawn(async move {
            nastra_module_hello::serve(server_sock)
                .await
                .expect("module server stopped");
        });
        // Wait for the socket to appear.
        for _ in 0..100 {
            if sock.exists() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(sock.exists(), "hello module socket never appeared");

        // Discover the module from its real manifest
        // (crates/modules/hello/manifest.toml).
        let manifest_root = tempfile::tempdir().unwrap();
        let module_dir = manifest_root.path().join("hello");
        std::fs::create_dir_all(&module_dir).unwrap();
        std::fs::copy(
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../modules/hello/manifest.toml"
            ),
            module_dir.join("manifest.toml"),
        )
        .unwrap();

        let db_path = dir.path().join("nastra.db");
        let db = nastra_core::db::Db::open(&db_path).await.unwrap();
        db.migrate().await.unwrap();
        let mut state = AppState::open(db).await.unwrap();
        state.module_sock_dir = Some(sock_dir.path().to_path_buf());
        state.load_module_manifests_from(manifest_root.path());

        // The manifest module is present (conditions all pass → Active).
        {
            let modules = state.modules.read().unwrap();
            let hello = modules
                .get("hello")
                .expect("hello discovered from manifest");
            assert_eq!(hello.name.en, "Hello");
            assert_eq!(hello.state, nastra_protocol::ModuleState::Active);
        }

        let app = crate::router(state.clone());

        // Login.
        let body = serde_json::json!({
            "username": "admin",
            "password": "correct-horse",
            "init_code": state.init_code,
        });
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/v1/auth/login")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header("x-forwarded-for", "127.0.0.1")
                    .body(Body::from(serde_json::to_vec(&body).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let cookies: Vec<String> = resp
            .headers()
            .get_all(header::SET_COOKIE)
            .iter()
            .flat_map(|v| v.to_str().unwrap().split(", "))
            .map(str::to_string)
            .collect();
        let session = cookies
            .iter()
            .find(|c| c.starts_with(crate::state::SESSION_COOKIE))
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_string();

        // Proxy through to the real module.
        let resp = app
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/api/v1/modules/hello/proxy/info")
                    .header(header::COOKIE, &session)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        assert_eq!(
            status,
            StatusCode::OK,
            "body: {}",
            String::from_utf8_lossy(&bytes)
        );
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(json["id"], "hello");
        assert_eq!(json["api_version"], 1);
    }
}
