//! End-to-end tests for the v0.2 route modules, driven through the real
//! router with a temporary database.

use super::*;
use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use nastra_core::db::{NewUser, Role};
use nastra_protocol::ModuleState;
use tower::ServiceExt;

struct TestApp {
    app: Router,
    state: AppState,
    _dir: tempfile::TempDir,
}

async fn app() -> TestApp {
    let dir = tempfile::tempdir().unwrap();
    let db = nastra_core::db::Db::open(dir.path().join("nastra.db"))
        .await
        .unwrap();
    db.migrate().await.unwrap();
    let state = AppState::open(db).await.unwrap();
    TestApp {
        app: crate::router(state.clone()),
        state,
        _dir: dir,
    }
}

async fn send(app: &Router, req: Request<Body>) -> Response {
    app.clone().oneshot(req).await.unwrap()
}

async fn read_json(resp: Response) -> serde_json::Value {
    let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null)
}

async fn read_text(resp: Response) -> String {
    let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    String::from_utf8_lossy(&body).into_owned()
}

async fn login(
    app: &Router,
    username: &str,
    password: &str,
    init_code: Option<&str>,
) -> (String, String) {
    let mut body = serde_json::json!({ "username": username, "password": password });
    if let Some(code) = init_code {
        body["init_code"] = serde_json::Value::String(code.to_string());
    }
    let resp = send(
        app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/auth/login")
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-forwarded-for", "127.0.0.1")
            .body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK, "login should succeed");
    let cookies: Vec<String> = resp
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .flat_map(|v| v.to_str().unwrap().split(", "))
        .map(str::to_string)
        .collect();
    let session = cookies
        .iter()
        .find(|c| c.starts_with(&format!("{}=", crate::state::SESSION_COOKIE)))
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .trim_start_matches(&format!("{}=", crate::state::SESSION_COOKIE))
        .to_string();
    let csrf = cookies
        .iter()
        .find(|c| c.starts_with(&format!("{}=", crate::state::CSRF_COOKIE)))
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .trim_start_matches(&format!("{}=", crate::state::CSRF_COOKIE))
        .to_string();
    (session, csrf)
}

fn request(method: Method, uri: &str, session: &str, csrf: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri).header(
        header::COOKIE,
        format!(
            "{}={}; {}={csrf_val}",
            crate::state::SESSION_COOKIE,
            session,
            crate::state::CSRF_COOKIE,
            csrf_val = csrf.unwrap_or("")
        ),
    );
    if let Some(csrf) = csrf {
        builder = builder.header("x-nastra-csrf", csrf);
    }
    builder.body(Body::empty()).unwrap()
}

fn json_request(
    method: Method,
    uri: &str,
    session: &str,
    csrf: &str,
    body: &serde_json::Value,
) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .header(
            header::COOKIE,
            format!("{}={session}", crate::state::SESSION_COOKIE),
        )
        .header("x-nastra-csrf", csrf)
        .body(Body::from(serde_json::to_vec(body).unwrap()))
        .unwrap()
}

// --- services --------------------------------------------------------------

#[tokio::test]
async fn services_list_requires_auth_and_returns_units() {
    let t = app().await;
    let anon = send(&t.app, request(Method::GET, "/api/v1/services", "", None)).await;
    assert_eq!(anon.status(), StatusCode::UNAUTHORIZED);

    let (session, csrf) = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;
    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/services", &session, Some(&csrf)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let json = read_json(resp).await;
    let units = json.as_array().expect("unit array");
    assert!(units.iter().any(|u| u["name"] == "ssh.service"));
}

#[tokio::test]
async fn service_action_creates_job_and_notification() {
    let t = app().await;
    let (session, csrf) = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;

    // CSRF header is required on mutating calls.
    let no_csrf = send(
        &t.app,
        request(
            Method::POST,
            "/api/v1/services/ssh.service/restart",
            &session,
            None,
        ),
    )
    .await;
    assert_eq!(no_csrf.status(), StatusCode::FORBIDDEN);

    let resp = send(
        &t.app,
        request(
            Method::POST,
            "/api/v1/services/ssh.service/restart",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::ACCEPTED);
    let json = read_json(resp).await;
    assert_eq!(json["status"], "queued");
    let job_id = json["job_id"].as_str().unwrap().to_string();

    let resp = send(
        &t.app,
        request(
            Method::GET,
            &format!("/api/v1/jobs/{job_id}"),
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let job = read_json(resp).await;
    assert_eq!(job["status"], "succeeded");
    assert_eq!(job["action"], "restart");
    assert_eq!(job["target"], "ssh.service");

    // Unknown units are refused before a job is created.
    let resp = send(
        &t.app,
        request(
            Method::POST,
            "/api/v1/services/nosuch/start",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    assert_eq!(read_json(resp).await["code"], "SERVICE_NOT_FOUND");

    // Invalid actions are rejected.
    let resp = send(
        &t.app,
        request(
            Method::POST,
            "/api/v1/services/ssh.service/mask",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    // The completed action left a notification for the caller.
    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/notifications", &session, Some(&csrf)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let list = read_json(resp).await;
    assert_eq!(list["unread_count"], 1);
    assert_eq!(list["items"][0]["title"], "服务操作完成");
    assert_eq!(list["items"][0]["link"], "/app/services");
}

#[tokio::test]
async fn ordinary_users_may_read_but_not_manage() {
    let t = app().await;
    let _admin = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;
    let user = NewUser {
        username: "viewer".into(),
        password_hash: nastra_core::hash_password("viewer-password").unwrap(),
        role: Role::User,
        linux_user: None,
        linux_uid: None,
    };
    t.state.db.create_user(&user).await.unwrap();
    let (session, csrf) = login(&t.app, "viewer", "viewer-password", None).await;

    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/services", &session, Some(&csrf)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);

    let resp = send(
        &t.app,
        request(
            Method::POST,
            "/api/v1/services/ssh.service/stop",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert_eq!(read_json(resp).await["code"], "FORBIDDEN");
}

// --- resources -------------------------------------------------------------

#[tokio::test]
async fn resources_snapshot_has_the_documented_shape() {
    let t = app().await;
    let anon = send(
        &t.app,
        request(Method::GET, "/api/v1/system/resources", "", None),
    )
    .await;
    assert_eq!(anon.status(), StatusCode::UNAUTHORIZED);

    let (session, csrf) = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;
    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/system/resources",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let snap = read_json(resp).await;
    for key in [
        "timestamp",
        "cpu",
        "memory",
        "load_average",
        "process_count",
        "processes",
    ] {
        assert!(snap.get(key).is_some(), "missing {key}");
    }
    assert!(snap["memory"]["total_bytes"].as_u64().unwrap() > 0);
    assert!(snap["process_count"].as_u64().unwrap() > 0);
    assert_eq!(snap["load_average"].as_array().unwrap().len(), 3);
    let processes = snap["processes"].as_array().unwrap();
    assert_eq!(
        processes.len() as u64,
        snap["process_count"].as_u64().unwrap()
    );
    assert!(
        processes
            .iter()
            .any(|p| p["pid"].as_u64().unwrap() == std::process::id() as u64)
    );
}

// --- notifications ---------------------------------------------------------

#[tokio::test]
async fn notifications_paging_unread_filter_and_read_flow() {
    let t = app().await;
    let (session, csrf) = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;
    for i in 0..3 {
        notifications::notify(
            &t.state,
            "admin",
            notifications::NotificationLevel::Info,
            &format!("n{i}"),
            "body",
            None,
        )
        .await
        .unwrap();
    }

    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/notifications?limit=2",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    let page = read_json(resp).await;
    assert_eq!(page["items"].as_array().unwrap().len(), 2);
    assert_eq!(page["unread_count"], 3);
    let cursor = page["next_cursor"]
        .as_str()
        .expect("next_cursor")
        .to_string();

    let resp = send(
        &t.app,
        request(
            Method::GET,
            &format!("/api/v1/notifications?limit=2&cursor={cursor}"),
            &session,
            Some(&csrf),
        ),
    )
    .await;
    let page2 = read_json(resp).await;
    assert_eq!(page2["items"].as_array().unwrap().len(), 1);
    assert!(page2.get("next_cursor").is_none());

    // Unread filter returns the same items while everything is unread.
    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/notifications?unread=true",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(read_json(resp).await["items"].as_array().unwrap().len(), 3);

    // Mark one read (CSRF required).
    let id = page["items"][0]["id"].as_str().unwrap().to_string();
    let resp = send(
        &t.app,
        request(
            Method::PATCH,
            &format!("/api/v1/notifications/{id}/read"),
            &session,
            None,
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    let resp = send(
        &t.app,
        request(
            Method::PATCH,
            &format!("/api/v1/notifications/{id}/read"),
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(read_json(resp).await["unread_count"], 2);

    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/notifications?unread=true",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(read_json(resp).await["items"].as_array().unwrap().len(), 2);

    // Mark all read.
    let resp = send(
        &t.app,
        request(
            Method::POST,
            "/api/v1/notifications/read-all",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(read_json(resp).await["unread_count"], 0);

    // Unknown id is a 404.
    let resp = send(
        &t.app,
        request(
            Method::PATCH,
            "/api/v1/notifications/missing/read",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);

    // Clearing removes only the caller's rows.
    let resp = send(
        &t.app,
        request(
            Method::DELETE,
            "/api/v1/notifications",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(read_json(resp).await["deleted"], 3);
    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/notifications", &session, Some(&csrf)),
    )
    .await;
    assert_eq!(read_json(resp).await["items"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn notifications_stream_pushes_notification_new() {
    use tokio_stream::StreamExt;

    let t = app().await;
    let (session, csrf) = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;

    let anon = send(
        &t.app,
        request(Method::GET, "/api/v1/notifications/stream", "", None),
    )
    .await;
    assert_eq!(anon.status(), StatusCode::UNAUTHORIZED);

    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/notifications/stream",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let mut body = Box::pin(resp.into_body().into_data_stream());

    let state = t.state.clone();
    let sender = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        notifications::notify(
            &state,
            "admin",
            notifications::NotificationLevel::Warning,
            "同步已完成",
            "docs -> backup",
            Some("/app/settings"),
        )
        .await
        .unwrap();
    });

    let mut collected = String::new();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while !collected.contains("同步已完成") {
        let remain = deadline.saturating_duration_since(tokio::time::Instant::now());
        let chunk = tokio::time::timeout(remain, body.next())
            .await
            .expect("timed out waiting for SSE frame");
        match chunk {
            Some(Ok(bytes)) => collected.push_str(&String::from_utf8_lossy(&bytes)),
            _ => break,
        }
    }
    sender.await.unwrap();
    assert!(
        collected.contains("event: notification.new"),
        "missing event name in {collected}"
    );
    assert!(
        collected.contains("同步已完成"),
        "missing payload in {collected}"
    );
    assert!(collected.contains("\"level\":\"warning\""));
}

// --- storage ---------------------------------------------------------------

#[tokio::test]
async fn storage_endpoints_require_auth_and_return_documented_shapes() {
    let t = app().await;
    for path in [
        "/api/v1/storage/disks",
        "/api/v1/storage/arrays",
        "/api/v1/storage/filesystems",
        "/api/v1/storage/smart",
        "/api/v1/storage/sync",
    ] {
        let resp = send(&t.app, request(Method::GET, path, "", None)).await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "{path}");
    }
    let (session, csrf) = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;

    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/storage/disks", &session, Some(&csrf)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let json = read_json(resp).await;
    assert!(json["disks"].is_array(), "disks must be an array: {json}");

    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/storage/arrays", &session, Some(&csrf)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(read_json(resp).await["arrays"].is_array());

    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/storage/filesystems",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(read_json(resp).await["filesystems"].is_array());

    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/storage/smart", &session, Some(&csrf)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(read_json(resp).await["smart"].is_array());
}

#[tokio::test]
async fn storage_sync_rule_crud_round_trip() {
    let t = app().await;
    let (session, csrf) = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;

    // CSRF is required to create a rule.
    let create = serde_json::json!({
        "id": "backup-docs",
        "name": "文档备份",
        "source": "docs/notes",
        "target": { "kind": "local", "path": "data/docs" },
        "delete_extra": false
    });
    let resp = send(
        &t.app,
        json_request(Method::POST, "/api/v1/storage/sync", &session, "", &create),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/storage/sync",
            &session,
            &csrf,
            &create,
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CREATED);
    let rule = read_json(resp).await;
    assert_eq!(rule["id"], "backup-docs");
    assert_eq!(rule["name"], "文档备份");
    assert_eq!(rule["target"]["kind"], "local");
    assert_eq!(rule["target"]["path"], "data/docs");
    assert_eq!(rule["delete_extra"], false);

    // Duplicate id conflicts.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/storage/sync",
            &session,
            &csrf,
            &create,
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);

    // Listed through both the storage and the settings-page path.
    for path in ["/api/v1/storage/sync", "/api/v1/modules/sync/rules"] {
        let resp = send(&t.app, request(Method::GET, path, &session, Some(&csrf))).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let json = read_json(resp).await;
        assert_eq!(json["rules"].as_array().unwrap().len(), 1, "{path}");
        assert_eq!(json["rules"][0]["id"], "backup-docs");
    }

    // Patch.
    let patch = serde_json::json!({ "delete_extra": true, "name": "文档备份 2" });
    let resp = send(
        &t.app,
        json_request(
            Method::PATCH,
            "/api/v1/storage/sync/backup-docs",
            &session,
            &csrf,
            &patch,
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let updated = read_json(resp).await;
    assert_eq!(updated["delete_extra"], true);
    assert_eq!(updated["name"], "文档备份 2");

    // Validation failures.
    let remote = serde_json::json!({
        "id": "remote-rule",
        "source": "docs",
        "target": { "kind": "remote", "host": "nas.local", "path": "/backup" }
    });
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/storage/sync",
            &session,
            &csrf,
            &remote,
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NOT_IMPLEMENTED);
    let bad_source = serde_json::json!({
        "id": "bad-rule",
        "source": "/etc/passwd",
        "target": { "kind": "local", "path": "data/x" }
    });
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/storage/sync",
            &session,
            &csrf,
            &bad_source,
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    // Plan with no matching root is rejected as PATH_NOT_ALLOWED.
    let resp = send(
        &t.app,
        request(
            Method::POST,
            "/api/v1/storage/sync/backup-docs/plan",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert_eq!(read_json(resp).await["code"], "PATH_NOT_ALLOWED");

    // Delete.
    let resp = send(
        &t.app,
        request(
            Method::DELETE,
            "/api/v1/storage/sync/backup-docs",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/storage/sync/backup-docs",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

// --- files -----------------------------------------------------------------

fn text_part(boundary: &str, name: &str, value: &str, out: &mut Vec<u8>) {
    out.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    out.extend_from_slice(
        format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").as_bytes(),
    );
}

fn file_part(boundary: &str, name: &str, filename: &str, data: &[u8], out: &mut Vec<u8>) {
    out.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    out.extend_from_slice(
        format!(
            "Content-Disposition: form-data; name=\"{name}\"; filename=\"{filename}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        )
        .as_bytes(),
    );
    out.extend_from_slice(data);
    out.extend_from_slice(b"\r\n");
}

fn upload_request(
    uri: &str,
    session: &str,
    csrf: Option<&str>,
    boundary: &str,
    body: Vec<u8>,
) -> Request<Body> {
    let mut builder = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .header(
            header::COOKIE,
            format!("{}={session}", crate::state::SESSION_COOKIE),
        );
    if let Some(csrf) = csrf {
        builder = builder.header("x-nastra-csrf", csrf);
    }
    builder.body(Body::from(body)).unwrap()
}

#[tokio::test]
async fn files_roots_entries_upload_download_and_copy() {
    let t = app().await;
    // Point the files module at a temporary root and mark it active.
    let root_dir = tempfile::tempdir().unwrap();
    let docs = root_dir.path().join("docs");
    std::fs::create_dir_all(&docs).unwrap();
    std::fs::write(docs.join("existing.txt"), b"hello world").unwrap();
    files::test_roots::set(Some(vec![files::RootEntry {
        id: "docs".into(),
        path: docs.display().to_string(),
        display_name: "文档".into(),
        writable: true,
    }]));
    t.state
        .modules
        .write()
        .unwrap()
        .get_mut("files")
        .unwrap()
        .state = ModuleState::Active;

    let (session, csrf) = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;

    // roots
    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/files/roots", &session, Some(&csrf)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let json = read_json(resp).await;
    assert_eq!(json["roots"][0]["id"], "docs");
    assert_eq!(json["roots"][0]["display_name"], "文档");
    assert_eq!(json["roots"][0]["writable"], true);
    // docs/api.md path naming alias works too.
    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/modules/files/roots",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);

    // entries: paginated, cursor continues the listing.
    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/files/entries?path=docs&limit=1",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let page = read_json(resp).await;
    assert_eq!(page["entries"].as_array().unwrap().len(), 1);
    assert_eq!(page["entries"][0]["name"], "existing.txt");
    assert_eq!(page["entries"][0]["kind"], "file");
    assert!(page.get("next_cursor").is_none());

    // entries: traversal is refused with PATH_NOT_ALLOWED.
    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/files/entries?path=docs/../etc",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert_eq!(read_json(resp).await["code"], "PATH_NOT_ALLOWED");

    // download full file
    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/files/download?path=docs/existing.txt",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers().get(header::CONTENT_DISPOSITION).unwrap(),
        "attachment; filename=\"existing.txt\""
    );
    assert_eq!(read_text(resp).await, "hello world");

    // download with Range → 206
    let mut range_req = request(
        Method::GET,
        "/api/v1/files/download?path=docs/existing.txt",
        &session,
        Some(&csrf),
    );
    range_req
        .headers_mut()
        .insert(header::RANGE, "bytes=0-4".parse().unwrap());
    let resp = send(&t.app, range_req).await;
    assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        resp.headers().get(header::CONTENT_RANGE).unwrap(),
        "bytes 0-4/11"
    );
    assert_eq!(read_text(resp).await, "hello");

    // download missing file → 404 FILE_NOT_FOUND
    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/files/download?path=docs/nope.txt",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    assert_eq!(read_json(resp).await["code"], "FILE_NOT_FOUND");

    // upload: CSRF required
    let boundary = "nastraBoundary123";
    let mut body = Vec::new();
    text_part(boundary, "path", "docs", &mut body);
    text_part(boundary, "conflict", "fail", &mut body);
    file_part(boundary, "file", "note.txt", b"payload", &mut body);
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    let resp = send(
        &t.app,
        upload_request(
            "/api/v1/files/upload",
            &session,
            None,
            boundary,
            body.clone(),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // upload succeeds
    let resp = send(
        &t.app,
        upload_request(
            "/api/v1/files/upload",
            &session,
            Some(&csrf),
            boundary,
            body.clone(),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CREATED);
    let uploaded = read_json(resp).await;
    assert_eq!(uploaded["name"], "note.txt");
    assert_eq!(uploaded["size"], 7);
    assert_eq!(std::fs::read(docs.join("note.txt")).unwrap(), b"payload");
    // No temp files left behind.
    let names: Vec<String> = std::fs::read_dir(&docs)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        names.iter().all(|n| !n.starts_with(".nastra-upload-")),
        "{names:?}"
    );

    // upload again with conflict=fail → 409 TARGET_EXISTS
    let resp = send(
        &t.app,
        upload_request(
            "/api/v1/files/upload",
            &session,
            Some(&csrf),
            boundary,
            body.clone(),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    assert_eq!(read_json(resp).await["code"], "TARGET_EXISTS");

    // conflict=rename picks the next free name
    let mut rename_body = Vec::new();
    text_part(boundary, "path", "docs", &mut rename_body);
    text_part(boundary, "conflict", "rename", &mut rename_body);
    file_part(boundary, "file", "note.txt", b"second", &mut rename_body);
    rename_body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    let resp = send(
        &t.app,
        upload_request(
            "/api/v1/files/upload",
            &session,
            Some(&csrf),
            boundary,
            rename_body,
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CREATED);
    assert_eq!(read_json(resp).await["name"], "note (1).txt");

    // upload into an unknown root → PATH_NOT_ALLOWED
    let mut bad_body = Vec::new();
    text_part(boundary, "path", "missing", &mut bad_body);
    file_part(boundary, "file", "x.txt", b"x", &mut bad_body);
    bad_body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    let resp = send(
        &t.app,
        upload_request(
            "/api/v1/files/upload",
            &session,
            Some(&csrf),
            boundary,
            bad_body,
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert_eq!(read_json(resp).await["code"], "PATH_NOT_ALLOWED");

    // copy → 202 {job_id, status: queued}
    let copy_body = serde_json::json!({
        "source": "docs/existing.txt",
        "target": "docs/copied.txt",
        "conflict": "fail"
    });
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/files/copy",
            &session,
            &csrf,
            &copy_body,
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::ACCEPTED);
    let accepted = read_json(resp).await;
    assert_eq!(accepted["status"], "queued");
    assert!(accepted["job_id"].as_str().unwrap().starts_with("job-"));

    // move on an unknown root is rejected before any job is created.
    let move_body = serde_json::json!({
        "source": "docs/existing.txt",
        "target": "nowhere/x.txt"
    });
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/files/move",
            &session,
            &csrf,
            &move_body,
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert_eq!(read_json(resp).await["code"], "PATH_NOT_ALLOWED");

    files::test_roots::set(None);
}

// --- device tokens ----------------------------------------------------------

#[tokio::test]
async fn device_token_create_list_and_revoke() {
    let t = app().await;
    let (session, csrf) = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;

    // Create: the raw token is returned exactly once.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/auth/device-tokens",
            &session,
            &csrf,
            &serde_json::json!({ "name": "workstation" }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CREATED);
    let created = read_json(resp).await;
    let raw = created["token"].as_str().unwrap().to_string();
    assert!(!raw.is_empty());
    let token_id = created["id"].as_str().unwrap().to_string();

    // Bearer authentication works against a normal authenticated endpoint.
    let bearer = Request::builder()
        .method(Method::GET)
        .uri("/api/v1/system")
        .header(header::AUTHORIZATION, format!("Bearer {raw}"))
        .body(Body::empty())
        .unwrap();
    let resp = send(&t.app, bearer).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let who = read_json(resp).await;
    assert_eq!(who["hostname"], t.state.system_info().hostname);

    // Listed without the raw secret.
    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/auth/device-tokens", &session, None),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let listed = read_json(resp).await;
    let tokens = listed["tokens"].as_array().unwrap();
    assert_eq!(tokens.len(), 1);
    assert_eq!(tokens[0]["id"], token_id.as_str());
    assert!(tokens[0].get("token").is_none());

    // Revocation is immediate: the Bearer call fails afterwards.
    let resp = send(
        &t.app,
        request(
            Method::DELETE,
            &format!("/api/v1/auth/device-tokens/{token_id}"),
            &session,
            None,
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let bearer = Request::builder()
        .method(Method::GET)
        .uri("/api/v1/system")
        .header(header::AUTHORIZATION, format!("Bearer {raw}"))
        .body(Body::empty())
        .unwrap();
    let resp = send(&t.app, bearer).await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn device_tokens_are_per_user() {
    let t = app().await;
    let (session, csrf) = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/auth/device-tokens",
            &session,
            &csrf,
            &serde_json::json!({ "name": "laptop" }),
        ),
    )
    .await;
    let raw = read_json(resp).await["token"].as_str().unwrap().to_string();

    // A second account cannot see or revoke the first one's token.
    t.state
        .db
        .create_user(&NewUser {
            username: "alice".into(),
            password_hash: nastra_core::hash_password("alice-pass").unwrap(),
            role: Role::User,
            linux_user: None,
            linux_uid: None,
        })
        .await
        .unwrap();
    let (alice_session, alice_csrf) = login(&t.app, "alice", "alice-pass", None).await;
    let resp = send(
        &t.app,
        request(
            Method::DELETE,
            "/api/v1/auth/device-tokens/does-not-exist",
            &alice_session,
            Some(&alice_csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);

    // Alice's own list is empty even though admin has a token.
    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/auth/device-tokens",
            &alice_session,
            None,
        ),
    )
    .await;
    assert_eq!(read_json(resp).await["tokens"].as_array().unwrap().len(), 0);

    // And admin's token still authenticates.
    let bearer = Request::builder()
        .method(Method::GET)
        .uri("/api/v1/system")
        .header(header::AUTHORIZATION, format!("Bearer {raw}"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(&t.app, bearer).await.status(), StatusCode::OK);
}

// --- first-boot initialization code -----------------------------------------

#[tokio::test]
async fn init_code_survives_restart_and_is_consumed() {
    let dir = tempfile::tempdir().unwrap();
    let open = || async {
        let db = nastra_core::db::Db::open(dir.path().join("nastra.db"))
            .await
            .unwrap();
        db.migrate().await.unwrap();
        AppState::open(db).await.unwrap()
    };

    // First boot: code is generated and persisted.
    let state = open().await;
    let code = state.current_init_code();
    assert!(!code.is_empty());

    // Restart: the same code is served, not a fresh one.
    let state = open().await;
    assert_eq!(state.current_init_code(), code);

    // Initialization consumes the code and clears it from the database.
    let body = serde_json::json!({
        "username": "admin",
        "password": "test-password",
        "init_code": code
    });
    let app = crate::router(state.clone());
    let resp = send(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/auth/login")
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-forwarded-for", "127.0.0.1")
            .body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(state.current_init_code(), "");
    assert!(state.db.get_setting("init_code").await.unwrap().is_none());

    // A later restart keeps it empty: no account can be re-initialized.
    let state = open().await;
    assert_eq!(state.current_init_code(), "");
}

// --- external service addresses ---------------------------------------------

#[tokio::test]
async fn external_urls_roundtrip_and_merge() {
    let t = app().await;
    let (session, csrf) = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;

    // Unknown module: 404.
    let resp = send(
        &t.app,
        json_request(
            Method::PUT,
            "/api/v1/settings/external-urls/nope",
            &session,
            &csrf,
            &serde_json::json!({ "internal": "http://x.local" }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);

    // Built-in modules are not external services: rejected.
    let resp = send(
        &t.app,
        json_request(
            Method::PUT,
            "/api/v1/settings/external-urls/services",
            &session,
            &csrf,
            &serde_json::json!({ "internal": "http://x.local" }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    // Register a manifest-style external module, then store addresses.
    t.state.modules.write().unwrap().insert(
        "1panel".into(),
        nastra_protocol::ModuleSummary {
            id: "1panel".into(),
            version: "0.1.0".into(),
            name: nastra_protocol::LocalizedName {
                zh: "面板".into(),
                en: "Panel".into(),
            },
            state: nastra_protocol::ModuleState::External,
            provider: "external".into(),
            reason: None,
            permissions: vec![],
            providers: vec!["external".into()],
            external_urls: None,
        },
    );

    // Invalid URL shape is rejected before touching storage.
    let resp = send(
        &t.app,
        json_request(
            Method::PUT,
            "/api/v1/settings/external-urls/1panel",
            &session,
            &csrf,
            &serde_json::json!({ "internal": "ftp://x" }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    // Both addresses empty is rejected.
    let resp = send(
        &t.app,
        json_request(
            Method::PUT,
            "/api/v1/settings/external-urls/1panel",
            &session,
            &csrf,
            &serde_json::json!({}),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    // Valid save merges into the module list immediately...
    let resp = send(
        &t.app,
        json_request(
            Method::PUT,
            "/api/v1/settings/external-urls/1panel",
            &session,
            &csrf,
            &serde_json::json!({
                "internal": "http://192.168.1.10:8080",
                "external": "https://panel.example.com"
            }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let summary = t
        .state
        .modules
        .read()
        .unwrap()
        .get("1panel")
        .cloned()
        .unwrap();
    let urls = summary.external_urls.expect("urls merged");
    assert_eq!(urls.internal.as_deref(), Some("http://192.168.1.10:8080"));
    assert_eq!(urls.external.as_deref(), Some("https://panel.example.com"));

    // ...and the module list endpoint exposes them.
    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/modules", &session, None),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let json = read_json(resp).await;
    let module = json
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == "1panel")
        .expect("1panel in list");
    assert_eq!(
        module["external_urls"]["external"],
        "https://panel.example.com"
    );

    // GET returns the stored addresses.
    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/settings/external-urls/1panel",
            &session,
            None,
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        read_json(resp).await["internal"],
        "http://192.168.1.10:8080"
    );
}

#[tokio::test]
async fn external_urls_survive_restart() {
    let dir = tempfile::tempdir().unwrap();
    let open = || async {
        let db = nastra_core::db::Db::open(dir.path().join("nastra.db"))
            .await
            .unwrap();
        db.migrate().await.unwrap();
        AppState::open(db).await.unwrap()
    };
    let state = open().await;
    state.modules.write().unwrap().insert(
        "1panel".into(),
        nastra_protocol::ModuleSummary {
            id: "1panel".into(),
            version: "0.1.0".into(),
            name: nastra_protocol::LocalizedName {
                zh: "面板".into(),
                en: "Panel".into(),
            },
            state: nastra_protocol::ModuleState::External,
            provider: "external".into(),
            reason: None,
            permissions: vec![],
            providers: vec!["external".into()],
            external_urls: None,
        },
    );
    state
        .db
        .set_setting(
            &crate::router::settings::external_urls_key("1panel"),
            r#"{"internal":"http://lan:8080"}"#,
        )
        .await
        .unwrap();

    // A restart reloads the stored addresses.
    let state = open().await;
    // Re-register the module as manifests would on a real boot.
    state.modules.write().unwrap().insert(
        "1panel".into(),
        nastra_protocol::ModuleSummary {
            id: "1panel".into(),
            version: "0.1.0".into(),
            name: nastra_protocol::LocalizedName {
                zh: "面板".into(),
                en: "Panel".into(),
            },
            state: nastra_protocol::ModuleState::External,
            provider: "external".into(),
            reason: None,
            permissions: vec![],
            providers: vec!["external".into()],
            external_urls: None,
        },
    );
    crate::router::settings::load_stored_external_urls(&state)
        .await
        .unwrap();
    let summary = state
        .modules
        .read()
        .unwrap()
        .get("1panel")
        .cloned()
        .unwrap();
    assert_eq!(
        summary
            .external_urls
            .expect("urls restored")
            .internal
            .as_deref(),
        Some("http://lan:8080")
    );
}

// --- static file serving -----------------------------------------------------

#[tokio::test]
async fn static_files_serve_desktop_and_spa_fallback() {
    let t = app().await;
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("assets")).unwrap();
    std::fs::write(dir.path().join("index.html"), "<html>shell</html>").unwrap();
    std::fs::write(dir.path().join("assets/app.js"), "console.log(1)").unwrap();

    // Point the fallback at the temporary root by setting the env var is
    // process-global; instead call the handler directly.
    unsafe { std::env::set_var("NASTRA_WEB_DIST", dir.path()) };
    let resp = send(
        &t.app,
        Request::builder()
            .method(Method::GET)
            .uri("/")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let text = read_text(resp).await;
    assert!(text.contains("shell"));

    // SPA fallback: /app/dashboard has no file, returns index.html.
    let resp = send(
        &t.app,
        Request::builder()
            .method(Method::GET)
            .uri("/app/dashboard")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(read_text(resp).await.contains("shell"));
    unsafe { std::env::remove_var("NASTRA_WEB_DIST") };

    // Path traversal never escapes the root: the client may send a raw
    // target with encoded dots (the HTTP layer normalizes literal `..`).
    unsafe { std::env::set_var("NASTRA_WEB_DIST", dir.path()) };
    let resp = send(
        &t.app,
        Request::builder()
            .method(Method::GET)
            .uri("/%2e%2e/secret.txt")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    unsafe { std::env::remove_var("NASTRA_WEB_DIST") };
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

// --- shares ----------------------------------------------------------------

/// Fake capability probe: reports command probes whose binary is listed as
/// available, everything else unavailable (development-host behaviour).
struct FakeProbe {
    available: Vec<&'static str>,
}

impl nastra_platform::ProbeEvaluator for FakeProbe {
    fn evaluate(&self, probe: &nastra_platform::ProbeKind) -> nastra_platform::ProbeResult {
        let name = match probe {
            nastra_platform::ProbeKind::Command { command, .. } => command.clone(),
            _ => String::new(),
        };
        nastra_platform::ProbeResult {
            available: self.available.iter().any(|c| *c == name),
            detail: None,
        }
    }
}

/// Seed the SMB/NFS units (inactive) into the fallback unit list.
fn seed_share_units(state: &AppState) {
    let mut units = state.units.write().unwrap();
    units.push(crate::state::AppState::test_unit("smbd.service", false));
    units.push(crate::state::AppState::test_unit(
        "nfs-server.service",
        false,
    ));
}

fn shares_protocol(json: &serde_json::Value, id: &str) -> serde_json::Value {
    json["protocols"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["protocol"] == id)
        .unwrap_or_else(|| panic!("protocol {id} missing in {json}"))
        .clone()
}

#[tokio::test]
async fn shares_status_and_unmanaged_plan_refusal() {
    let t = app().await;
    let anon = send(&t.app, request(Method::GET, "/api/v1/shares", "", None)).await;
    assert_eq!(anon.status(), StatusCode::UNAUTHORIZED);

    let (session, csrf) = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;

    // Dev host: probes unavailable, both protocols unmanaged but HTTP 200.
    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/shares", &session, Some(&csrf)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let json = read_json(resp).await;
    let protocols = json["protocols"].as_array().unwrap();
    assert_eq!(protocols.len(), 2);
    assert_eq!(protocols[0]["protocol"], "smb");
    assert_eq!(protocols[1]["protocol"], "nfs");
    for item in protocols {
        assert_eq!(item["status"], "unmanaged");
        assert!(item["packages"].is_array(), "{item}");
        assert!(item["reason"].is_string());
        assert!(item.get("service").is_none());
    }

    // Plan on an unmanaged protocol: deliberate 409, never a 500.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/shares/smb/plan",
            &session,
            &csrf,
            &serde_json::json!({ "enabled": true }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    let body = read_json(resp).await;
    assert_eq!(body["code"], "UNSUPPORTED");
    assert!(body["message"].as_str().unwrap().contains("samba"));

    // Unknown protocol: 404 SERVICE_NOT_FOUND.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/shares/ftp/plan",
            &session,
            &csrf,
            &serde_json::json!({ "enabled": true }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    assert_eq!(read_json(resp).await["code"], "SERVICE_NOT_FOUND");

    // Missing/invalid body: 400 INVALID_REQUEST.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/shares/smb/plan",
            &session,
            &csrf,
            &serde_json::json!({}),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert_eq!(read_json(resp).await["code"], "INVALID_REQUEST");
}

#[tokio::test]
async fn shares_managed_enable_disable_round_trip() {
    let t = app().await;
    // Fake probe reports samba and NFS installed; seed both units (inactive).
    t.state.set_probe(std::sync::Arc::new(FakeProbe {
        available: vec!["smbd", "exportfs"],
    }));
    seed_share_units(&t.state);

    let (session, csrf) = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;

    // Status: installed but inactive → disabled, with the resolved unit.
    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/shares", &session, Some(&csrf)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let smb = shares_protocol(&read_json(resp).await, "smb");
    assert_eq!(smb["status"], "disabled");
    assert_eq!(smb["service"], "smbd.service");
    assert!(smb.get("packages").is_none());

    // Already-disabled plan is refused with 409 INVALID_REQUEST.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/shares/smb/plan",
            &session,
            &csrf,
            &serde_json::json!({ "enabled": false }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    assert_eq!(read_json(resp).await["code"], "INVALID_REQUEST");

    // Plan enable → 200 with two steps and an impact line.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/shares/smb/plan",
            &session,
            &csrf,
            &serde_json::json!({ "enabled": true }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let plan = read_json(resp).await;
    let plan_id = plan["plan_id"].as_str().unwrap().to_string();
    assert_eq!(plan["steps"].as_array().unwrap().len(), 2);
    assert!(plan["impact"].as_str().unwrap().contains("SMB"));
    assert!(plan["expires_at"].as_u64().unwrap() > 0);

    // Unknown plan id → 404 INVALID_REQUEST.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/shares/smb/apply",
            &session,
            &csrf,
            &serde_json::json!({ "plan_id": "no-such-plan" }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    assert_eq!(read_json(resp).await["code"], "INVALID_REQUEST");

    // Apply → enabled, job succeeded, response carries the fresh status.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/shares/smb/apply",
            &session,
            &csrf,
            &serde_json::json!({ "plan_id": plan_id }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let applied = read_json(resp).await;
    assert_eq!(applied["ok"], true);
    assert_eq!(applied["protocol"]["status"], "enabled");
    let job_id = applied["job_id"].as_str().unwrap().to_string();
    let job = t.state.job(&job_id).await.unwrap().unwrap();
    assert_eq!(job.status, nastra_protocol::JobStatus::Succeeded);
    assert_eq!(job.action, "shares.enable");
    assert_eq!(job.target, "smb");

    // GET now says enabled.
    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/shares", &session, Some(&csrf)),
    )
    .await;
    assert_eq!(
        shares_protocol(&read_json(resp).await, "smb")["status"],
        "enabled"
    );

    // Reusing the consumed plan → 404.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/shares/smb/apply",
            &session,
            &csrf,
            &serde_json::json!({ "plan_id": plan_id }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);

    // Already-enabled plan is refused.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/shares/smb/plan",
            &session,
            &csrf,
            &serde_json::json!({ "enabled": true }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    assert_eq!(read_json(resp).await["code"], "INVALID_REQUEST");

    // Plan disable, then flip the unit underneath it → PLAN_STALE.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/shares/smb/plan",
            &session,
            &csrf,
            &serde_json::json!({ "enabled": false }),
        ),
    )
    .await;
    let stale_id = read_json(resp).await["plan_id"]
        .as_str()
        .unwrap()
        .to_string();
    crate::state::set_unit_active(&t.state, "smbd.service", false);
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/shares/smb/apply",
            &session,
            &csrf,
            &serde_json::json!({ "plan_id": stale_id }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    assert_eq!(read_json(resp).await["code"], "PLAN_STALE");

    // Fresh plan → apply → disabled (the unit is active again after the
    // stale apply was refused).
    crate::state::set_unit_active(&t.state, "smbd.service", true);
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/shares/smb/plan",
            &session,
            &csrf,
            &serde_json::json!({ "enabled": false }),
        ),
    )
    .await;
    let plan = read_json(resp).await;
    let plan_id = plan["plan_id"].as_str().unwrap().to_string();
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/shares/smb/apply",
            &session,
            &csrf,
            &serde_json::json!({ "plan_id": plan_id }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(read_json(resp).await["protocol"]["status"], "disabled");
}

#[tokio::test]
async fn shares_apply_rejects_plan_for_other_protocol() {
    let t = app().await;
    t.state.set_probe(std::sync::Arc::new(FakeProbe {
        available: vec!["smbd", "exportfs"],
    }));
    seed_share_units(&t.state);
    let (session, csrf) = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;

    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/shares/smb/plan",
            &session,
            &csrf,
            &serde_json::json!({ "enabled": true }),
        ),
    )
    .await;
    let plan_id = read_json(resp).await["plan_id"]
        .as_str()
        .unwrap()
        .to_string();

    // The SMB plan applied against nfs is a 400, not applied.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/shares/nfs/apply",
            &session,
            &csrf,
            &serde_json::json!({ "plan_id": plan_id }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert_eq!(read_json(resp).await["code"], "INVALID_REQUEST");
}

#[tokio::test]
async fn shares_write_requires_admin() {
    let t = app().await;
    let _admin = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;
    t.state
        .db
        .create_user(&NewUser {
            username: "viewer".into(),
            password_hash: nastra_core::hash_password("viewer-password").unwrap(),
            role: Role::User,
            linux_user: None,
            linux_uid: None,
        })
        .await
        .unwrap();
    let (session, csrf) = login(&t.app, "viewer", "viewer-password", None).await;

    // Ordinary users may read...
    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/shares", &session, Some(&csrf)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);

    // ...but not plan.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/shares/smb/plan",
            &session,
            &csrf,
            &serde_json::json!({ "enabled": true }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert_eq!(read_json(resp).await["code"], "FORBIDDEN");

    // ...nor apply.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/shares/smb/apply",
            &session,
            &csrf,
            &serde_json::json!({ "plan_id": "whatever" }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}
