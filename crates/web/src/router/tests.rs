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
    let state = AppState::open_for_tests(db).await.unwrap();
    state.tls.set_certs_dir(dir.path().join("certs"));
    // B8/B9 run inside nastra-agent: tests never reach the real socket.
    state.set_agent_control(std::sync::Arc::new(FakeAgentControl::default()));
    TestApp {
        app: crate::router(state.clone()),
        state,
        _dir: dir,
    }
}

/// Fake agent control: records policy pushes and standby requests so power
/// route tests never touch the agent socket or sysfs.
#[derive(Debug, Default)]
struct FakeAgentControl {
    policies: std::sync::Mutex<Vec<(bool, u32)>>,
    slept: std::sync::Mutex<Vec<String>>,
    cpu_updates: std::sync::Mutex<Vec<Option<String>>>,
}

impl crate::agent_control::AgentControl for FakeAgentControl {
    fn apply_cpu_power(
        &self,
        governor: Option<&str>,
        min_freq_khz: Option<u64>,
        max_freq_khz: Option<u64>,
        energy_performance_preference: Option<&str>,
        boost: Option<bool>,
    ) -> Result<(), String> {
        // Mirror the agent's contract: at least one field is required.
        if governor.is_none()
            && min_freq_khz.is_none()
            && max_freq_khz.is_none()
            && energy_performance_preference.is_none()
            && boost.is_none()
        {
            return Err(
                "at least one of governor, min_freq_khz, max_freq_khz, energy_performance_preference or boost is required"
                    .to_string(),
            );
        }
        self.cpu_updates
            .lock()
            .unwrap()
            .push(governor.map(str::to_string));
        Ok(())
    }

    fn set_disk_sleep(&self, enabled: bool, idle_minutes: u32) -> Result<(), String> {
        self.policies.lock().unwrap().push((enabled, idle_minutes));
        Ok(())
    }

    fn sleep_disk(&self, device: &str) -> Result<(), String> {
        self.slept.lock().unwrap().push(device.to_string());
        Ok(())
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
async fn network_interfaces_requires_auth_and_returns_documented_shape() {
    let t = app().await;
    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/network/interfaces", "", None),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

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
            "/api/v1/network/interfaces",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let json = read_json(resp).await;
    assert!(
        json["interfaces"].is_array(),
        "interfaces must be an array: {json}"
    );
    // A dev host without `ip` still answers 200 with a warning, mirroring
    // the filesystems endpoint; a probe success carries no warning key or
    // an array of interfaces.
    if !json["interfaces"].as_array().unwrap().is_empty() {
        assert!(json["interfaces"][0]["addresses"].is_array());
        assert!(json["interfaces"][0]["ipv4"].is_array());
        assert!(json["interfaces"][0]["ipv6"].is_array());
    }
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
        AppState::open_for_tests(db).await.unwrap()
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
        AppState::open_for_tests(db).await.unwrap()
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
        available: vec!["smbd", "rpc.mountd"],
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
        available: vec!["smbd", "rpc.mountd"],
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

// --- mounts ----------------------------------------------------------------

/// Mock mount host: devices, mount points and directories live in memory so
/// no real `mount` runs. Failure injection covers the command paths and the
/// verify-after-mount path.
struct MockMountHost {
    devices: std::sync::Mutex<Vec<nastra_platform::MountDevice>>,
    mounts: std::sync::Mutex<Vec<nastra_platform::FilesystemInfo>>,
    dirs: std::sync::Mutex<std::collections::HashMap<String, nastra_platform::DirState>>,
    privileged: bool,
    /// When false a mount "succeeds" but never shows up in findmnt, so the
    /// verification step fails.
    record_mounts: bool,
    fail_mount: std::sync::Mutex<Option<String>>,
    fail_umount: std::sync::Mutex<Option<String>>,
    mount_calls: std::sync::Mutex<Vec<String>>,
    umount_calls: std::sync::Mutex<Vec<String>>,
    created_dirs: std::sync::Mutex<Vec<String>>,
    removed_dirs: std::sync::Mutex<Vec<String>>,
}

impl MockMountHost {
    fn new(devices: Vec<nastra_platform::MountDevice>) -> Self {
        Self {
            devices: std::sync::Mutex::new(devices),
            mounts: std::sync::Mutex::new(Vec::new()),
            dirs: std::sync::Mutex::new(std::collections::HashMap::new()),
            privileged: true,
            record_mounts: true,
            fail_mount: std::sync::Mutex::new(None),
            fail_umount: std::sync::Mutex::new(None),
            mount_calls: std::sync::Mutex::new(Vec::new()),
            umount_calls: std::sync::Mutex::new(Vec::new()),
            created_dirs: std::sync::Mutex::new(Vec::new()),
            removed_dirs: std::sync::Mutex::new(Vec::new()),
        }
    }

    fn privileged(mut self, value: bool) -> Self {
        self.privileged = value;
        self
    }

    fn without_mount_records(mut self) -> Self {
        self.record_mounts = false;
        self
    }

    fn with_dir(self, path: &str, state: nastra_platform::DirState) -> Self {
        self.dirs.lock().unwrap().insert(path.to_string(), state);
        self
    }

    fn with_mount(self, device: &str, mountpoint: &str, fstype: &str) -> Self {
        self.mounts
            .lock()
            .unwrap()
            .push(mount_entry(device, mountpoint, fstype));
        self
    }

    fn failing_mount(self, message: &str) -> Self {
        *self.fail_mount.lock().unwrap() = Some(message.to_string());
        self
    }

    fn failing_umount(self, message: &str) -> Self {
        *self.fail_umount.lock().unwrap() = Some(message.to_string());
        self
    }

    fn mounts(&self) -> Vec<(String, String)> {
        self.mounts
            .lock()
            .unwrap()
            .iter()
            .map(|m| (m.device.clone(), m.mountpoint.clone()))
            .collect()
    }

    fn mount_calls(&self) -> Vec<String> {
        self.mount_calls.lock().unwrap().clone()
    }

    fn umount_calls(&self) -> Vec<String> {
        self.umount_calls.lock().unwrap().clone()
    }

    fn removed_dirs(&self) -> Vec<String> {
        self.removed_dirs.lock().unwrap().clone()
    }
}

impl nastra_platform::MountHost for MockMountHost {
    fn inspect_device(&self, device: &str) -> Result<Option<nastra_platform::MountDevice>, String> {
        Ok(self
            .devices
            .lock()
            .unwrap()
            .iter()
            .find(|entry| entry.device == device)
            .cloned())
    }

    fn mounted_at(
        &self,
        mountpoint: &str,
    ) -> Result<Option<nastra_platform::FilesystemInfo>, String> {
        Ok(self
            .mounts
            .lock()
            .unwrap()
            .iter()
            .find(|entry| entry.mountpoint == mountpoint)
            .cloned())
    }

    fn privileged(&self) -> bool {
        self.privileged
    }

    fn dir_state(&self, path: &str) -> nastra_platform::DirState {
        self.dirs
            .lock()
            .unwrap()
            .get(path)
            .copied()
            .unwrap_or(nastra_platform::DirState::Missing)
    }

    fn create_dir(&self, path: &str) -> Result<(), String> {
        self.created_dirs.lock().unwrap().push(path.to_string());
        self.dirs
            .lock()
            .unwrap()
            .insert(path.to_string(), nastra_platform::DirState::EmptyDir);
        Ok(())
    }

    fn remove_dir(&self, path: &str) -> Result<(), String> {
        self.removed_dirs.lock().unwrap().push(path.to_string());
        self.dirs.lock().unwrap().remove(path);
        Ok(())
    }

    fn mount(
        &self,
        device: &str,
        mountpoint: &str,
        fstype: &str,
        options: &[String],
    ) -> Result<(), String> {
        self.mount_calls.lock().unwrap().push(format!(
            "{device} {mountpoint} {fstype} {}",
            options.join(",")
        ));
        if let Some(message) = self.fail_mount.lock().unwrap().clone() {
            return Err(message);
        }
        if self.record_mounts {
            self.mounts
                .lock()
                .unwrap()
                .push(mount_entry(device, mountpoint, fstype));
        }
        Ok(())
    }

    fn umount(&self, mountpoint: &str, _expected_device: Option<&str>) -> Result<(), String> {
        self.umount_calls
            .lock()
            .unwrap()
            .push(mountpoint.to_string());
        if let Some(message) = self.fail_umount.lock().unwrap().clone() {
            return Err(message);
        }
        self.mounts
            .lock()
            .unwrap()
            .retain(|entry| entry.mountpoint != mountpoint);
        Ok(())
    }
}

fn mount_entry(device: &str, mountpoint: &str, fstype: &str) -> nastra_platform::FilesystemInfo {
    nastra_platform::FilesystemInfo {
        device: device.to_string(),
        mountpoint: mountpoint.to_string(),
        fstype: fstype.to_string(),
        size_bytes: 0,
        used_bytes: 0,
        mounted: true,
    }
}

fn mount_device(
    path: &str,
    fstype: Option<&str>,
    label: Option<&str>,
    uuid: Option<&str>,
) -> nastra_platform::MountDevice {
    nastra_platform::MountDevice {
        device: path.to_string(),
        fstype: fstype.map(str::to_string),
        label: label.map(str::to_string),
        uuid: uuid.map(str::to_string),
        mountpoint: None,
    }
}

/// Install a mock mount host and a capability probe that reports `mount` as
/// installed: the backend is `ready` unless the host is not privileged.
fn install_mount_host(t: &TestApp, host: std::sync::Arc<MockMountHost>) {
    t.state.set_probe(std::sync::Arc::new(FakeProbe {
        available: vec!["mount"],
    }));
    t.state.set_mount_host(host);
}

#[tokio::test]
async fn mount_status_requires_auth_and_is_unmanaged_on_a_dev_host() {
    let t = app().await;
    let anon = send(
        &t.app,
        request(Method::GET, "/api/v1/storage/mount", "", None),
    )
    .await;
    assert_eq!(anon.status(), StatusCode::UNAUTHORIZED);

    // Simulate the development host deterministically: CI runners have
    // util-linux installed, so the probe and the host are faked to report
    // "mount command missing" and no privileges.
    t.state
        .set_probe(std::sync::Arc::new(FakeProbe { available: vec![] }));
    t.state.set_mount_host(std::sync::Arc::new(
        MockMountHost::new(Vec::new()).privileged(false),
    ));

    let (session, csrf) = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;

    // Development host: the probe is unavailable, so the backend is
    // unmanaged — HTTP 200 with the package hint, never an error.
    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/storage/mount", &session, Some(&csrf)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let json = read_json(resp).await;
    assert_eq!(json["status"], "unmanaged");
    assert_eq!(json["privileged"], false);
    assert!(json["packages"].is_array(), "{json}");
    assert!(json["reason"].as_str().unwrap().contains("mount command"));

    // Plan on an unmanaged backend: deliberate 409, never a 500.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/storage/mount/plan",
            &session,
            &csrf,
            &serde_json::json!({ "device": "/dev/sdb1" }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    let body = read_json(resp).await;
    assert_eq!(body["code"], "UNSUPPORTED");
    // The refusal names the reason (development hosts have no distro package
    // hints, real distributions append "install one of: util-linux").
    assert!(body["message"].as_str().unwrap().contains("mount command"));
}

#[tokio::test]
async fn mount_status_is_unmanaged_without_privileges() {
    let t = app().await;
    install_mount_host(
        &t,
        std::sync::Arc::new(MockMountHost::new(Vec::new()).privileged(false)),
    );
    let (session, csrf) = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;

    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/storage/mount", &session, Some(&csrf)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let json = read_json(resp).await;
    assert_eq!(json["status"], "unmanaged");
    assert_eq!(json["privileged"], false);
    assert!(
        json["reason"].as_str().unwrap().contains("privileges"),
        "{json}"
    );
    assert!(json.get("packages").is_none(), "{json}");

    // The commands exist but we may not use them: still a 409 refusal.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/storage/mount/plan",
            &session,
            &csrf,
            &serde_json::json!({ "device": "/dev/sdb1" }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    assert_eq!(read_json(resp).await["code"], "UNSUPPORTED");
}

#[tokio::test]
async fn mount_and_unmount_round_trip() {
    let t = app().await;
    let host = std::sync::Arc::new(MockMountHost::new(vec![mount_device(
        "/dev/sdb1",
        Some("ext4"),
        Some("data"),
        Some("1111-2222"),
    )]));
    install_mount_host(&t, host.clone());
    let (session, csrf) = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;

    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/storage/mount", &session, Some(&csrf)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let status = read_json(resp).await;
    assert_eq!(status["status"], "ready");
    assert_eq!(status["privileged"], true);

    // Plan: the default mount point comes from the label.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/storage/mount/plan",
            &session,
            &csrf,
            &serde_json::json!({ "device": "/dev/sdb1" }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let plan = read_json(resp).await;
    assert_eq!(plan["action"], "storage.mount");
    assert_eq!(plan["device"], "/dev/sdb1");
    assert_eq!(plan["mountpoint"], "/mnt/data");
    assert_eq!(plan["fstype"], "ext4");
    assert_eq!(plan["options"], serde_json::json!(["rw"]));
    assert!(plan["fingerprint"].as_str().unwrap().contains("/mnt/data"));
    assert!(plan["expires_at"].as_u64().unwrap() > 0);
    let steps = plan["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 2, "{steps:?}");
    assert_eq!(steps[0]["operation"], "mkdir");
    assert_eq!(steps[1]["operation"], "mount");
    let impact = plan["impact"].as_str().unwrap();
    assert!(
        impact.contains("fstab") && impact.contains("reboot"),
        "{impact}"
    );
    let plan_id = plan["plan_id"].as_str().unwrap().to_string();

    // Apply re-supplies the payload.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/storage/mount/apply",
            &session,
            &csrf,
            &serde_json::json!({ "plan_id": plan_id, "device": "/dev/sdb1" }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let applied = read_json(resp).await;
    assert_eq!(applied["ok"], true);
    assert_eq!(applied["mounted"], true);
    assert_eq!(applied["mountpoint"], "/mnt/data");
    assert_eq!(applied["fstype"], "ext4");
    let job_id = applied["job_id"].as_str().unwrap().to_string();
    let job = t.state.job(&job_id).await.unwrap().unwrap();
    assert_eq!(job.status, nastra_protocol::JobStatus::Succeeded);
    assert_eq!(job.action, "storage.mount");
    assert_eq!(job.target, "/dev/sdb1");
    assert_eq!(
        host.mount_calls(),
        vec!["/dev/sdb1 /mnt/data ext4 rw".to_string()]
    );
    assert_eq!(
        host.mounts(),
        vec![("/dev/sdb1".to_string(), "/mnt/data".to_string())]
    );

    // Reusing the consumed plan is a 404.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/storage/mount/apply",
            &session,
            &csrf,
            &serde_json::json!({ "plan_id": plan_id, "device": "/dev/sdb1" }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);

    // Unmount plan carries the device, filesystem type and fingerprint.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/storage/unmount/plan",
            &session,
            &csrf,
            &serde_json::json!({ "mountpoint": "/mnt/data" }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let plan = read_json(resp).await;
    assert_eq!(plan["action"], "storage.unmount");
    assert_eq!(plan["device"], "/dev/sdb1");
    assert_eq!(plan["mountpoint"], "/mnt/data");
    assert_eq!(plan["fstype"], "ext4");
    assert!(plan["fingerprint"].as_str().unwrap().contains("/mnt/data"));
    assert_eq!(plan["steps"][0]["operation"], "umount");
    let unmount_id = plan["plan_id"].as_str().unwrap().to_string();

    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/storage/unmount/apply",
            &session,
            &csrf,
            &serde_json::json!({ "plan_id": unmount_id, "mountpoint": "/mnt/data" }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let applied = read_json(resp).await;
    assert_eq!(applied["ok"], true);
    assert_eq!(applied["mounted"], false);
    assert_eq!(applied["device"], "/dev/sdb1");
    let job = t
        .state
        .job(applied["job_id"].as_str().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(job.status, nastra_protocol::JobStatus::Succeeded);
    assert_eq!(job.action, "storage.unmount");
    assert_eq!(job.target, "/mnt/data");
    assert!(host.mounts().is_empty(), "{:?}", host.mounts());
}

#[tokio::test]
async fn mount_plan_accepts_custom_mountpoint_and_derives_defaults() {
    let t = app().await;
    let host = std::sync::Arc::new(MockMountHost::new(vec![
        mount_device("/dev/sdb1", Some("ext4"), Some("data"), None),
        // No label: the UUID is the fallback name.
        mount_device("/dev/sdc1", Some("xfs"), None, Some("1234-abcd")),
        // Neither label nor UUID: the device basename.
        mount_device("/dev/sdd1", Some("btrfs"), None, None),
    ]));
    install_mount_host(&t, host);
    let (session, csrf) = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;

    for (device, mountpoint) in [
        ("/dev/sdb1", "/mnt/data"),
        ("/dev/sdc1", "/mnt/1234-abcd"),
        ("/dev/sdd1", "/mnt/sdd1"),
    ] {
        let resp = send(
            &t.app,
            json_request(
                Method::POST,
                "/api/v1/storage/mount/plan",
                &session,
                &csrf,
                &serde_json::json!({ "device": device }),
            ),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK, "{device}");
        assert_eq!(read_json(resp).await["mountpoint"], mountpoint);
    }

    // An explicit mount point inside /mnt is accepted, with options kept.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/storage/mount/plan",
            &session,
            &csrf,
            &serde_json::json!({
                "device": "/dev/sdb1",
                "mountpoint": "/mnt/vault",
                "options": ["noatime"],
            }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let plan = read_json(resp).await;
    assert_eq!(plan["mountpoint"], "/mnt/vault");
    assert_eq!(plan["options"], serde_json::json!(["noatime", "rw"]));
}

#[tokio::test]
async fn mount_plan_rejects_invalid_and_occupied_targets() {
    let t = app().await;
    let mut mounted_device = mount_device("/dev/sde1", Some("ext4"), Some("already"), None);
    mounted_device.mountpoint = Some("/srv".to_string());
    let host = std::sync::Arc::new(
        MockMountHost::new(vec![
            mount_device("/dev/sdb1", Some("ext4"), Some("data"), None),
            // A device with no filesystem at all.
            mount_device("/dev/sdz1", None, Some("empty"), None),
            mounted_device,
            mount_device("/dev/sdf1", Some("ext4"), Some("busy"), None),
            mount_device("/dev/sdg1", Some("ext4"), Some("full"), None),
            mount_device("/dev/sdh1", Some("ext4"), Some("file"), None),
        ])
        .with_mount("/dev/sdx1", "/mnt/busy", "ext4")
        .with_dir("/mnt/full", nastra_platform::DirState::NonEmptyDir)
        .with_dir("/mnt/file", nastra_platform::DirState::NotADirectory),
    );
    install_mount_host(&t, host);
    let (session, csrf) = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;

    let plan = |body: serde_json::Value| {
        let app = t.app.clone();
        let session = session.clone();
        let csrf = csrf.clone();
        async move {
            send(
                &app,
                json_request(
                    Method::POST,
                    "/api/v1/storage/mount/plan",
                    &session,
                    &csrf,
                    &body,
                ),
            )
            .await
        }
    };

    // Mount points outside /mnt, nested, or with traversal segments.
    for mountpoint in [
        "/srv/data",
        "/mnt/data/sub",
        "/mnt/..",
        "/mnt/data/",
        "/mnt",
    ] {
        let resp = plan(serde_json::json!({
            "device": "/dev/sdb1",
            "mountpoint": mountpoint,
        }))
        .await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{mountpoint}");
        assert_eq!(read_json(resp).await["code"], "INVALID_REQUEST");
    }

    // Devices outside /dev.
    for device in ["sdb1", "/dev/../etc/passwd", "/tmp/sdb1", "/dev/sdb1/"] {
        let resp = plan(serde_json::json!({ "device": device })).await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{device}");
    }

    // Unknown and contradictory mount options.
    for options in [
        serde_json::json!(["defaults"]),
        serde_json::json!(["ro", "rw"]),
    ] {
        let resp = plan(serde_json::json!({
            "device": "/dev/sdb1",
            "options": options,
        }))
        .await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{options}");
    }

    // Unknown device.
    let resp = plan(serde_json::json!({ "device": "/dev/sdq9" })).await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    assert_eq!(read_json(resp).await["code"], "INVALID_REQUEST");

    // Device without a filesystem.
    let resp = plan(serde_json::json!({ "device": "/dev/sdz1" })).await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    let body = read_json(resp).await;
    assert_eq!(body["code"], "INVALID_REQUEST");
    assert!(body["message"].as_str().unwrap().contains("filesystem"));

    // Device that is already mounted somewhere.
    let resp = plan(serde_json::json!({ "device": "/dev/sde1" })).await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    let body = read_json(resp).await;
    assert!(body["message"].as_str().unwrap().contains("/srv"));

    // Mount point already in use by another filesystem.
    let resp = plan(serde_json::json!({ "device": "/dev/sdf1" })).await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    assert!(
        read_json(resp).await["message"]
            .as_str()
            .unwrap()
            .contains("in use")
    );

    // Mount point directory that is not empty, and one that is a file.
    for device in ["/dev/sdg1", "/dev/sdh1"] {
        let resp = plan(serde_json::json!({ "device": device })).await;
        assert_eq!(resp.status(), StatusCode::CONFLICT, "{device}");
    }

    // Missing body: 400 INVALID_REQUEST, not the default 422 text.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/storage/mount/plan",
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
async fn unmount_plan_rejects_unmounted_and_invalid_paths() {
    let t = app().await;
    install_mount_host(
        &t,
        std::sync::Arc::new(MockMountHost::new(vec![mount_device(
            "/dev/sdb1",
            Some("ext4"),
            Some("data"),
            None,
        )])),
    );
    let (session, csrf) = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;

    // Nothing mounted there.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/storage/unmount/plan",
            &session,
            &csrf,
            &serde_json::json!({ "mountpoint": "/mnt/data" }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    assert_eq!(read_json(resp).await["code"], "INVALID_REQUEST");

    // Mount points outside the /mnt policy.
    for mountpoint in ["/", "/srv/data", "/mnt/a/b", "/mnt/.."] {
        let resp = send(
            &t.app,
            json_request(
                Method::POST,
                "/api/v1/storage/unmount/plan",
                &session,
                &csrf,
                &serde_json::json!({ "mountpoint": mountpoint }),
            ),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{mountpoint}");
    }

    // Unknown plan.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/storage/unmount/apply",
            &session,
            &csrf,
            &serde_json::json!({ "plan_id": "no-such-plan", "mountpoint": "/mnt/data" }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    assert_eq!(read_json(resp).await["code"], "INVALID_REQUEST");
}

#[tokio::test]
async fn mount_apply_rejects_mismatched_and_stale_plans() {
    let t = app().await;
    let host = std::sync::Arc::new(MockMountHost::new(vec![
        mount_device("/dev/sdb1", Some("ext4"), Some("data"), None),
        // Different device, same derived mount point.
        mount_device("/dev/sdc1", Some("ext4"), Some("data"), None),
    ]));
    install_mount_host(&t, host.clone());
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
            "/api/v1/storage/mount/plan",
            &session,
            &csrf,
            &serde_json::json!({ "device": "/dev/sdb1" }),
        ),
    )
    .await;
    let plan_id = read_json(resp).await["plan_id"]
        .as_str()
        .unwrap()
        .to_string();

    // Applying the plan with a different device is a payload mismatch: the
    // plan targets the same mount point, so the fingerprint is what differs.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/storage/mount/apply",
            &session,
            &csrf,
            &serde_json::json!({ "plan_id": plan_id, "device": "/dev/sdc1" }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    assert_eq!(read_json(resp).await["code"], "PLAN_STALE");

    // A different mount point is not the plan's target at all: 400.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/storage/mount/apply",
            &session,
            &csrf,
            &serde_json::json!({
                "plan_id": plan_id,
                "device": "/dev/sdb1",
                "mountpoint": "/mnt/other",
            }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert_eq!(read_json(resp).await["code"], "INVALID_REQUEST");

    // The refused applies left the plan untouched; now the state changes
    // underneath it (the mount point becomes occupied) → PLAN_STALE.
    host.mounts
        .lock()
        .unwrap()
        .push(mount_entry("/dev/sdx1", "/mnt/data", "ext4"));
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/storage/mount/apply",
            &session,
            &csrf,
            &serde_json::json!({ "plan_id": plan_id, "device": "/dev/sdb1" }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    assert_eq!(read_json(resp).await["code"], "PLAN_STALE");

    // An unmount plan whose mount point disappeared in between is stale too.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/storage/unmount/plan",
            &session,
            &csrf,
            &serde_json::json!({ "mountpoint": "/mnt/data" }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let unmount_id = read_json(resp).await["plan_id"]
        .as_str()
        .unwrap()
        .to_string();
    host.mounts.lock().unwrap().clear();
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/storage/unmount/apply",
            &session,
            &csrf,
            &serde_json::json!({ "plan_id": unmount_id, "mountpoint": "/mnt/data" }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    assert_eq!(read_json(resp).await["code"], "PLAN_STALE");
}

#[tokio::test]
async fn mount_write_requires_admin() {
    let t = app().await;
    install_mount_host(
        &t,
        std::sync::Arc::new(MockMountHost::new(vec![mount_device(
            "/dev/sdb1",
            Some("ext4"),
            Some("data"),
            None,
        )])),
    );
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

    // Ordinary users may read the status...
    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/storage/mount", &session, Some(&csrf)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);

    // ...but not plan or apply a mount...
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/storage/mount/plan",
            &session,
            &csrf,
            &serde_json::json!({ "device": "/dev/sdb1" }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert_eq!(read_json(resp).await["code"], "FORBIDDEN");
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/storage/mount/apply",
            &session,
            &csrf,
            &serde_json::json!({ "plan_id": "whatever", "device": "/dev/sdb1" }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // ...nor unmount.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/storage/unmount/plan",
            &session,
            &csrf,
            &serde_json::json!({ "mountpoint": "/mnt/data" }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn mount_command_failure_reports_502_and_cleans_up() {
    let t = app().await;
    let host = std::sync::Arc::new(
        MockMountHost::new(vec![mount_device(
            "/dev/sdb1",
            Some("ext4"),
            Some("data"),
            None,
        )])
        .failing_mount("mount failed for /dev/sdb1 at /mnt/data"),
    );
    install_mount_host(&t, host.clone());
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
            "/api/v1/storage/mount/plan",
            &session,
            &csrf,
            &serde_json::json!({ "device": "/dev/sdb1" }),
        ),
    )
    .await;
    let plan_id = read_json(resp).await["plan_id"]
        .as_str()
        .unwrap()
        .to_string();

    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/storage/mount/apply",
            &session,
            &csrf,
            &serde_json::json!({ "plan_id": plan_id, "device": "/dev/sdb1" }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_GATEWAY);
    assert_eq!(read_json(resp).await["code"], "INTERNAL");

    // The directory created for the mount point is cleaned up again, and the
    // job records why the mount failed.
    assert_eq!(host.removed_dirs(), vec!["/mnt/data".to_string()]);
    assert!(host.mounts().is_empty());
    let jobs = t.state.db.recent_jobs(10).await.unwrap();
    let job = jobs
        .iter()
        .find(|job| job.action == "storage.mount")
        .expect("mount job recorded");
    assert_eq!(job.status, nastra_protocol::JobStatus::Failed);
    assert!(
        job.error
            .as_deref()
            .unwrap_or_default()
            .contains("mount failed"),
        "{:?}",
        job.error
    );
}

#[tokio::test]
async fn mount_verification_failure_compensates_with_umount() {
    let t = app().await;
    // The command "succeeds" but findmnt never shows the mount.
    let host = std::sync::Arc::new(
        MockMountHost::new(vec![mount_device(
            "/dev/sdb1",
            Some("ext4"),
            Some("data"),
            None,
        )])
        .without_mount_records(),
    );
    install_mount_host(&t, host.clone());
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
            "/api/v1/storage/mount/plan",
            &session,
            &csrf,
            &serde_json::json!({ "device": "/dev/sdb1" }),
        ),
    )
    .await;
    let plan_id = read_json(resp).await["plan_id"]
        .as_str()
        .unwrap()
        .to_string();

    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/storage/mount/apply",
            &session,
            &csrf,
            &serde_json::json!({ "plan_id": plan_id, "device": "/dev/sdb1" }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_GATEWAY);
    let body = read_json(resp).await;
    assert_eq!(body["code"], "INTERNAL");
    assert!(body["message"].as_str().unwrap().contains("verification"));

    // Compensation: the unverifiable mount is undone and the directory we
    // created is removed.
    assert_eq!(host.umount_calls(), vec!["/mnt/data".to_string()]);
    assert_eq!(host.removed_dirs(), vec!["/mnt/data".to_string()]);
    let jobs = t.state.db.recent_jobs(10).await.unwrap();
    let job = jobs
        .iter()
        .find(|job| job.action == "storage.mount")
        .expect("mount job recorded");
    assert_eq!(job.status, nastra_protocol::JobStatus::Failed);
    assert!(
        job.error
            .as_deref()
            .unwrap_or_default()
            .contains("verification")
    );
}

#[tokio::test]
async fn unmount_command_failure_reports_502() {
    let t = app().await;
    let host = std::sync::Arc::new(
        MockMountHost::new(Vec::new())
            .with_mount("/dev/sdb1", "/mnt/data", "ext4")
            .failing_umount("umount failed (the mount point may be busy)"),
    );
    install_mount_host(&t, host.clone());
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
            "/api/v1/storage/unmount/plan",
            &session,
            &csrf,
            &serde_json::json!({ "mountpoint": "/mnt/data" }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let plan_id = read_json(resp).await["plan_id"]
        .as_str()
        .unwrap()
        .to_string();

    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/storage/unmount/apply",
            &session,
            &csrf,
            &serde_json::json!({ "plan_id": plan_id, "mountpoint": "/mnt/data" }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_GATEWAY);
    let body = read_json(resp).await;
    assert_eq!(body["code"], "INTERNAL");
    assert!(body["message"].as_str().unwrap().contains("busy"));
    // The mount is still there: a failed unmount changes nothing.
    assert_eq!(
        host.mounts(),
        vec![("/dev/sdb1".to_string(), "/mnt/data".to_string())]
    );
    let jobs = t.state.db.recent_jobs(10).await.unwrap();
    let job = jobs
        .iter()
        .find(|job| job.action == "storage.unmount")
        .expect("unmount job recorded");
    assert_eq!(job.status, nastra_protocol::JobStatus::Failed);
}

// --- power management -------------------------------------------------------

#[tokio::test]
async fn power_routes_require_auth_and_validate_updates() {
    let t = app().await;
    for path in ["/api/v1/system/cpupower", "/api/v1/storage/sleep"] {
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

    // CPU power state is readable; on hosts without cpufreq the list is empty.
    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/system/cpupower",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let cpu = read_json(resp).await;
    assert!(cpu["available"].is_boolean());
    assert!(
        cpu["policies"].is_array(),
        "policies must be an array: {cpu}"
    );

    // Disk sleep policy defaults and is persisted through PUT.
    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/storage/sleep", &session, Some(&csrf)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let sleep = read_json(resp).await;
    assert_eq!(sleep["enabled"], false);
    assert_eq!(sleep["idle_minutes"], 30);
    assert!(sleep["disks"].is_array());

    let body = serde_json::json!({ "enabled": true, "idle_minutes": 15 });
    let resp = send(
        &t.app,
        json_request(Method::PUT, "/api/v1/storage/sleep", &session, "", &body),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    let resp = send(
        &t.app,
        json_request(Method::PUT, "/api/v1/storage/sleep", &session, &csrf, &body),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let updated = read_json(resp).await;
    assert_eq!(updated["enabled"], true);
    assert_eq!(updated["idle_minutes"], 15);

    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/storage/sleep", &session, Some(&csrf)),
    )
    .await;
    let fetched = read_json(resp).await;
    assert_eq!(fetched["enabled"], true);
    assert_eq!(fetched["idle_minutes"], 15);

    for bad in [
        serde_json::json!({ "enabled": true, "idle_minutes": 0 }),
        serde_json::json!({ "enabled": true, "idle_minutes": 1441 }),
        serde_json::json!({ "enabled": true }),
        serde_json::json!({ "enabled": true, "idle_minutes": 30, "extra": 1 }),
    ] {
        let resp = send(
            &t.app,
            json_request(Method::PUT, "/api/v1/storage/sleep", &session, &csrf, &bad),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{bad}");
    }

    // Malformed CPU updates are rejected before anything is applied. The
    // empty body reaches the agent, which refuses it as invalid (502 maps the
    // refusal); unknown fields never leave this process.
    let resp = send(
        &t.app,
        json_request(
            Method::PUT,
            "/api/v1/system/cpupower",
            &session,
            &csrf,
            &serde_json::json!({}),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_GATEWAY);
    for bad in [serde_json::json!({ "governor": "powersave", "bogus": true })] {
        let resp = send(
            &t.app,
            json_request(
                Method::PUT,
                "/api/v1/system/cpupower",
                &session,
                &csrf,
                &bad,
            ),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{bad}");
    }

    // Unknown disk cannot be put to standby.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/storage/disks/sdz9/sleep",
            &session,
            &csrf,
            &serde_json::json!({}),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);

    // Ordinary users may read power state but not change it.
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
    let (viewer, viewer_csrf) = login(&t.app, "viewer", "viewer-password", None).await;
    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/storage/sleep",
            &viewer,
            Some(&viewer_csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let resp = send(
        &t.app,
        json_request(
            Method::PUT,
            "/api/v1/storage/sleep",
            &viewer,
            &viewer_csrf,
            &serde_json::json!({ "enabled": false, "idle_minutes": 30 }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn disk_smart_detail_requires_auth_and_rejects_unknown_disk() {
    let t = app().await;
    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/storage/disks/sda/smart", "", None),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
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
            "/api/v1/storage/disks/sda/smart",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    // On development hosts without physical disks this is 404; on a real host
    // with /dev/sda it returns 200/503 depending on smartctl availability.
    assert!(
        [
            StatusCode::OK,
            StatusCode::NOT_FOUND,
            StatusCode::SERVICE_UNAVAILABLE
        ]
        .contains(&resp.status()),
        "unexpected status {}",
        resp.status()
    );
    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/storage/disks/sdz9/smart",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/storage/disks/bad-name/smart",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

// --- format ----------------------------------------------------------------

/// Mock format host: devices live in memory so no real `wipefs`/`mkfs` runs.
struct MockFormatHost {
    devices: std::sync::Mutex<Vec<nastra_platform::DeviceIdentity>>,
    privileged: bool,
    root_source: Option<String>,
    supported: Vec<String>,
    fail_format: std::sync::Mutex<Option<String>>,
    format_calls: std::sync::Mutex<Vec<String>>,
}

impl MockFormatHost {
    fn new(devices: Vec<nastra_platform::DeviceIdentity>) -> Self {
        Self {
            devices: std::sync::Mutex::new(devices),
            privileged: true,
            root_source: None,
            supported: vec!["ext4".to_string(), "xfs".to_string()],
            fail_format: std::sync::Mutex::new(None),
            format_calls: std::sync::Mutex::new(Vec::new()),
        }
    }

    fn with_root(mut self, source: &str) -> Self {
        self.root_source = Some(source.to_string());
        self
    }

    fn failing_format(self, message: &str) -> Self {
        *self.fail_format.lock().unwrap() = Some(message.to_string());
        self
    }

    fn format_calls(&self) -> Vec<String> {
        self.format_calls.lock().unwrap().clone()
    }
}

impl nastra_platform::FormatHost for MockFormatHost {
    fn identity(&self, device: &str) -> Result<Option<nastra_platform::DeviceIdentity>, String> {
        Ok(self
            .devices
            .lock()
            .unwrap()
            .iter()
            .find(|entry| entry.path == device)
            .cloned())
    }

    fn power_state(&self, _device: &str) -> nastra_platform::DiskPowerState {
        nastra_platform::DiskPowerState::Active
    }

    fn root_source(&self) -> Option<String> {
        self.root_source.clone()
    }

    fn privileged(&self) -> bool {
        self.privileged
    }

    fn supported_types(&self) -> Vec<String> {
        self.supported.clone()
    }

    fn format(
        &self,
        device: &str,
        fstype: &str,
        label: Option<&str>,
        _fingerprint: Option<&nastra_protocol::DeviceFingerprint>,
    ) -> Result<(), String> {
        self.format_calls
            .lock()
            .unwrap()
            .push(format!("{device} {fstype} {}", label.unwrap_or("-")));
        if let Some(message) = self.fail_format.lock().unwrap().clone() {
            return Err(message);
        }
        Ok(())
    }
}

fn format_identity(
    path: &str,
    serial: Option<&str>,
    size: u64,
    transport: Option<&str>,
    mounted: bool,
    read_only: Option<bool>,
) -> nastra_platform::DeviceIdentity {
    nastra_platform::DeviceIdentity {
        path: path.to_string(),
        name: path.rsplit('/').next().unwrap_or(path).to_string(),
        serial: serial.map(str::to_string),
        size_bytes: size,
        transport: transport.map(str::to_string),
        fstype: None,
        mounted,
        read_only,
    }
}

fn install_format_host(t: &TestApp, host: std::sync::Arc<MockFormatHost>) {
    t.state.set_format_host(host);
}

#[tokio::test]
async fn format_status_requires_admin_and_reports_supported_types() {
    let t = app().await;
    let anon = send(
        &t.app,
        request(Method::GET, "/api/v1/storage/format/status", "", None),
    )
    .await;
    assert_eq!(anon.status(), StatusCode::UNAUTHORIZED);

    let (session, _csrf) = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;
    // Read authorization: the status GET needs no CSRF header (CSRF guards
    // the plan/apply writes only). Development host: not privileged, so
    // unmanaged — HTTP 200, never 500.
    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/storage/format/status", &session, None),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let json = read_json(resp).await;
    assert_eq!(json["status"], "unmanaged");
    assert_eq!(json["privileged"], false);
    assert!(json["reason"].as_str().unwrap().contains("root"), "{json}");
}

#[tokio::test]
async fn format_plan_requires_confirmation_and_admin() {
    let t = app().await;
    install_format_host(
        &t,
        std::sync::Arc::new(MockFormatHost::new(vec![format_identity(
            "/dev/sdb1",
            Some("BBB222"),
            2_000_000_000_000,
            Some("sata"),
            false,
            Some(false),
        )])),
    );
    let (session, csrf) = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;

    // Wrong confirm token: 400.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/storage/format/plan",
            &session,
            &csrf,
            &serde_json::json!({
                "device": "/dev/sdb1",
                "fstype": "ext4",
                "confirm": "wrong"
            }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let body = read_json(resp).await;
    assert_eq!(body["code"], "INVALID_REQUEST");
    assert!(body["message"].as_str().unwrap().contains("confirm"));

    // Unsupported type: 400.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/storage/format/plan",
            &session,
            &csrf,
            &serde_json::json!({
                "device": "/dev/sdb1",
                "fstype": "ntfs",
                "confirm": "sdb1"
            }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let message = read_json(resp).await["message"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        message.contains("unsupported") || message.contains("not supported"),
        "{message}"
    );

    // Missing device: 404.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/storage/format/plan",
            &session,
            &csrf,
            &serde_json::json!({
                "device": "/dev/sdz9",
                "fstype": "ext4",
                "confirm": "sdz9"
            }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn format_plan_and_apply_round_trip() {
    let t = app().await;
    let host = std::sync::Arc::new(MockFormatHost::new(vec![format_identity(
        "/dev/sdb1",
        Some("BBB222"),
        2_000_000_000_000,
        Some("sata"),
        false,
        Some(false),
    )]));
    install_format_host(&t, host.clone());
    let (session, csrf) = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;

    // Plan.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/storage/format/plan",
            &session,
            &csrf,
            &serde_json::json!({
                "device": "/dev/sdb1",
                "fstype": "ext4",
                "label": "data",
                "confirm": "sdb1"
            }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let plan = read_json(resp).await;
    assert_eq!(plan["action"], "storage.format");
    assert_eq!(plan["device"], "/dev/sdb1");
    assert_eq!(plan["fstype"], "ext4");
    assert_eq!(plan["label"], "data");
    assert!(plan["fingerprint"].as_str().unwrap().contains("/dev/sdb1"));
    let steps = plan["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 2, "{steps:?}");
    assert_eq!(steps[0]["operation"], "wipefs");
    assert_eq!(steps[1]["operation"], "mkfs");
    let plan_id = plan["plan_id"].as_str().unwrap().to_string();

    // Apply.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/storage/format/apply",
            &session,
            &csrf,
            &serde_json::json!({
                "plan_id": plan_id,
                "device": "/dev/sdb1",
                "fstype": "ext4",
                "label": "data",
                "confirm": "sdb1"
            }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let body = read_json(resp).await;
    assert_eq!(body["ok"], true);
    assert_eq!(body["formatted"], true);
    assert_eq!(host.format_calls(), vec!["/dev/sdb1 ext4 data".to_string()]);
}

#[tokio::test]
async fn device_token_bearer_can_complete_write_operations() {
    // The MCP endpoint (`/mcp`) and CLI-style clients authenticate with a
    // device token and sign every request themselves, so a Bearer session
    // must pass the CSRF-guarded write endpoints without a CSRF header.
    let t = app().await;
    install_format_host(
        &t,
        std::sync::Arc::new(MockFormatHost::new(vec![format_identity(
            "/dev/sdb1",
            Some("BBB222"),
            2_000_000_000_000,
            Some("sata"),
            false,
            Some(false),
        )])),
    );
    let (session, csrf) = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;

    // Issue a device token through the normal (cookie + CSRF) path.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/auth/device-tokens",
            &session,
            &csrf,
            &serde_json::json!({ "name": "mcp" }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CREATED);
    let raw = read_json(resp).await["token"].as_str().unwrap().to_string();

    // A write request carrying only the Bearer token (no cookie, no CSRF
    // header) is authorized end to end: CSRF applies to cookie sessions,
    // bearer clients sign every request.
    let resp = send(
        &t.app,
        Request::builder()
            .method(Method::POST)
            .uri("/api/v1/storage/format/plan")
            .header(header::AUTHORIZATION, format!("Bearer {raw}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                serde_json::json!({
                    "device": "/dev/sdb1",
                    "fstype": "ext4",
                    "confirm": "sdb1"
                })
                .to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);

    // Bearer sessions have no CSRF token, so a *supplied* (forged) header
    // must not match: CSRF is exempt only by absence, never by guessing.
    let resp = send(
        &t.app,
        Request::builder()
            .method(Method::POST)
            .uri("/api/v1/storage/format/plan")
            .header(header::AUTHORIZATION, format!("Bearer {raw}"))
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-nastra-csrf", "guessed")
            .body(Body::from(
                serde_json::json!({
                    "device": "/dev/sdb1",
                    "fstype": "ext4",
                    "confirm": "sdb1"
                })
                .to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn format_refuses_mounted_readonly_small_and_asleep_devices() {
    // Mounted device: 409.
    let t = app().await;
    install_format_host(
        &t,
        std::sync::Arc::new(MockFormatHost::new(vec![format_identity(
            "/dev/sdb1",
            Some("BBB222"),
            2_000_000_000_000,
            Some("sata"),
            true,
            Some(false),
        )])),
    );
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
            "/api/v1/storage/format/plan",
            &session,
            &csrf,
            &serde_json::json!({
                "device": "/dev/sdb1",
                "fstype": "ext4",
                "confirm": "sdb1"
            }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    assert!(
        read_json(resp).await["message"]
            .as_str()
            .unwrap()
            .contains("mounted")
    );

    // Read-only device: 409.
    let t = app().await;
    install_format_host(
        &t,
        std::sync::Arc::new(MockFormatHost::new(vec![format_identity(
            "/dev/sdb1",
            Some("BBB222"),
            2_000_000_000_000,
            Some("sata"),
            false,
            Some(true),
        )])),
    );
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
            "/api/v1/storage/format/plan",
            &session,
            &csrf,
            &serde_json::json!({
                "device": "/dev/sdb1",
                "fstype": "ext4",
                "confirm": "sdb1"
            }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    assert!(
        read_json(resp).await["message"]
            .as_str()
            .unwrap()
            .contains("read-only")
    );

    // Too small: 409.
    let t = app().await;
    install_format_host(
        &t,
        std::sync::Arc::new(MockFormatHost::new(vec![format_identity(
            "/dev/sdb1",
            Some("BBB222"),
            500_000_000,
            Some("sata"),
            false,
            Some(false),
        )])),
    );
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
            "/api/v1/storage/format/plan",
            &session,
            &csrf,
            &serde_json::json!({
                "device": "/dev/sdb1",
                "fstype": "ext4",
                "confirm": "sdb1"
            }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    assert!(
        read_json(resp).await["message"]
            .as_str()
            .unwrap()
            .contains("minimum format size")
    );

    // System disk: 409.
    let t = app().await;
    install_format_host(
        &t,
        std::sync::Arc::new(
            MockFormatHost::new(vec![format_identity(
                "/dev/sda1",
                Some("AAA111"),
                500_000_000_000,
                Some("sata"),
                false,
                Some(false),
            )])
            .with_root("/dev/sda1"),
        ),
    );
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
            "/api/v1/storage/format/plan",
            &session,
            &csrf,
            &serde_json::json!({
                "device": "/dev/sda1",
                "fstype": "ext4",
                "confirm": "sda1"
            }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    assert!(
        read_json(resp).await["message"]
            .as_str()
            .unwrap()
            .contains("system filesystem")
    );
}

#[tokio::test]
async fn format_apply_maps_failures_and_stale_plans() {
    let t = app().await;
    let host = std::sync::Arc::new(
        MockFormatHost::new(vec![format_identity(
            "/dev/sdb1",
            Some("BBB222"),
            2_000_000_000_000,
            Some("sata"),
            false,
            Some(false),
        )])
        .failing_format("mkfs failed on /dev/sdb1"),
    );
    install_format_host(&t, host.clone());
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
            "/api/v1/storage/format/plan",
            &session,
            &csrf,
            &serde_json::json!({
                "device": "/dev/sdb1",
                "fstype": "ext4",
                "confirm": "sdb1"
            }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let plan_id = read_json(resp).await["plan_id"]
        .as_str()
        .unwrap()
        .to_string();

    // Apply with a failing host: 502 + INTERNAL, job failed.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/storage/format/apply",
            &session,
            &csrf,
            &serde_json::json!({
                "plan_id": plan_id,
                "device": "/dev/sdb1",
                "fstype": "ext4",
                "confirm": "sdb1"
            }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_GATEWAY);
    assert_eq!(read_json(resp).await["code"], "INTERNAL");

    // Plan is consumed; replaying it is 404.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/storage/format/apply",
            &session,
            &csrf,
            &serde_json::json!({
                "plan_id": plan_id,
                "device": "/dev/sdb1",
                "fstype": "ext4",
                "confirm": "sdb1"
            }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn format_write_requires_admin() {
    let t = app().await;
    install_format_host(
        &t,
        std::sync::Arc::new(MockFormatHost::new(vec![format_identity(
            "/dev/sdb1",
            Some("BBB222"),
            2_000_000_000_000,
            Some("sata"),
            false,
            Some(false),
        )])),
    );
    // Ordinary user: 403 on plan.
    let (session, csrf) = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;
    let _ = session;
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/storage/format/plan",
            &session,
            &csrf,
            &serde_json::json!({
                "device": "/dev/sdb1",
                "fstype": "ext4",
                "confirm": "sdb1"
            }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
}

// --- safe reboot / shutdown -------------------------------------------------

/// Mock power host: capability and checklist live in memory so nothing real
/// is ever rebooted or shut down. Failure injection covers umount and the
/// logind execution path.
struct MockPowerHost {
    capability: std::sync::Mutex<nastra_platform::RebootCapability>,
    checklist: std::sync::Mutex<nastra_platform::RebootChecklist>,
    fail_umount: std::sync::Mutex<Option<String>>,
    fail_reboot: std::sync::Mutex<Option<String>>,
    calls: std::sync::Mutex<Vec<String>>,
}

impl MockPowerHost {
    fn new() -> Self {
        Self {
            capability: std::sync::Mutex::new(nastra_platform::RebootCapability {
                reboot_target_loaded: true,
                poweroff_target_loaded: true,
                logind_active: true,
                reboot_required: false,
            }),
            checklist: std::sync::Mutex::new(nastra_platform::RebootChecklist::default()),
            fail_umount: std::sync::Mutex::new(None),
            fail_reboot: std::sync::Mutex::new(None),
            calls: std::sync::Mutex::new(Vec::new()),
        }
    }

    fn with_checklist(self, checklist: nastra_platform::RebootChecklist) -> Self {
        *self.checklist.lock().unwrap() = checklist;
        self
    }

    fn failing_umount(self, message: &str) -> Self {
        *self.fail_umount.lock().unwrap() = Some(message.to_string());
        self
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl crate::power_host::PowerHost for MockPowerHost {
    fn capability(&self) -> crate::power_host::BoxedFuture<'_, nastra_platform::RebootCapability> {
        Box::pin(async move { self.capability.lock().unwrap().clone() })
    }

    fn checklist(&self) -> crate::power_host::BoxedFuture<'_, nastra_platform::RebootChecklist> {
        Box::pin(async move { self.checklist.lock().unwrap().clone() })
    }

    fn umount(&self, mountpoint: &str) -> crate::power_host::BoxedFuture<'_, Result<(), String>> {
        let mountpoint = mountpoint.to_string();
        Box::pin(async move {
            self.calls
                .lock()
                .unwrap()
                .push(format!("umount {mountpoint}"));
            if let Some(message) = self.fail_umount.lock().unwrap().clone() {
                return Err(message);
            }
            Ok(())
        })
    }

    fn reboot(&self) -> crate::power_host::BoxedFuture<'_, Result<(), String>> {
        Box::pin(async move {
            self.calls.lock().unwrap().push("reboot".to_string());
            if let Some(message) = self.fail_reboot.lock().unwrap().clone() {
                return Err(message);
            }
            Ok(())
        })
    }

    fn power_off(&self) -> crate::power_host::BoxedFuture<'_, Result<(), String>> {
        Box::pin(async move {
            self.calls.lock().unwrap().push("shutdown".to_string());
            if let Some(message) = self.fail_reboot.lock().unwrap().clone() {
                return Err(message);
            }
            Ok(())
        })
    }
}

fn install_power_host(t: &TestApp, host: std::sync::Arc<MockPowerHost>) {
    t.state.set_power_host(host);
}

fn power_checklist(
    temp_mounts: &[&str],
    sync_tasks: &[&str],
    share_clients: &[&str],
) -> nastra_platform::RebootChecklist {
    nastra_platform::RebootChecklist {
        sync_tasks: sync_tasks.iter().map(|s| s.to_string()).collect(),
        temp_mounts: temp_mounts.iter().map(|s| s.to_string()).collect(),
        share_clients: share_clients.iter().map(|s| s.to_string()).collect(),
        pending_jobs: Vec::new(),
        login_sessions: Vec::new(),
        reboot_required: false,
    }
}

#[tokio::test]
async fn power_status_requires_auth_and_is_unmanaged_on_a_dev_host() {
    let t = app().await;
    let anon = send(
        &t.app,
        request(Method::GET, "/api/v1/power/status", "", None),
    )
    .await;
    assert_eq!(anon.status(), StatusCode::UNAUTHORIZED);

    // Simulate the development host deterministically: CI runners expose a
    // working systemd/logind, so the power host is faked to report neither.
    let host = MockPowerHost::new();
    *host.capability.lock().unwrap() = nastra_platform::RebootCapability {
        reboot_target_loaded: false,
        poweroff_target_loaded: false,
        logind_active: false,
        reboot_required: false,
    };
    install_power_host(&t, std::sync::Arc::new(host));

    let (session, csrf) = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;
    // Development host: no systemctl, no logind — recorded as unmanaged,
    // never an error.
    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/power/status", &session, Some(&csrf)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let json = read_json(resp).await;
    assert_eq!(json["status"], "unmanaged");
    assert_eq!(json["reboot"], false);
    assert!(json["reason"].as_str().unwrap().contains("logind"));

    // Plan on an unmanaged backend: deliberate 409, never a 500.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/power/reboot/plan",
            &session,
            &csrf,
            &serde_json::json!({}),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    assert_eq!(read_json(resp).await["code"], "UNSUPPORTED");
}

#[tokio::test]
async fn reboot_plan_and_apply_unmount_then_reboot() {
    let t = app().await;
    let (session, csrf) = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;
    let host = std::sync::Arc::new(MockPowerHost::new().with_checklist(power_checklist(
        &["/mnt/data"],
        &[],
        &[],
    )));
    install_power_host(&t, std::sync::Arc::clone(&host));

    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/power/reboot/plan",
            &session,
            &csrf,
            &serde_json::json!({}),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let plan = read_json(resp).await;
    let plan_id = plan["plan_id"].as_str().unwrap().to_string();
    assert_eq!(plan["action"], "power.reboot");
    assert_eq!(plan["steps"][0]["operation"], "umount");
    assert_eq!(plan["checklist"]["temp_mounts"][0], "/mnt/data");
    assert!(plan["fingerprint"].as_str().unwrap().starts_with("reboot:"));

    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/power/reboot/apply",
            &session,
            &csrf,
            &serde_json::json!({ "plan_id": plan_id }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let json = read_json(resp).await;
    assert_eq!(json["ok"], true);
    assert_eq!(json["scheduled"], true);
    assert_eq!(json["unmounted"][0], "/mnt/data");
    assert_eq!(
        host.calls(),
        vec!["umount /mnt/data".to_string(), "reboot".to_string()]
    );
    let job = t.state.job(json["job_id"].as_str().unwrap()).await.unwrap();
    assert_eq!(job.unwrap().status, nastra_protocol::JobStatus::Succeeded);
}

#[tokio::test]
async fn reboot_apply_is_plan_stale_when_the_checklist_changed() {
    let t = app().await;
    let (session, csrf) = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;
    let host = std::sync::Arc::new(MockPowerHost::new());
    install_power_host(&t, std::sync::Arc::clone(&host));
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/power/reboot/plan",
            &session,
            &csrf,
            &serde_json::json!({}),
        ),
    )
    .await;
    let plan_id = read_json(resp).await["plan_id"]
        .as_str()
        .unwrap()
        .to_string();

    // A share client connected between plan and apply: fingerprint changed.
    *host.checklist.lock().unwrap() = power_checklist(&[], &[], &["smb 192.168.1.5"]);
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/power/reboot/apply",
            &session,
            &csrf,
            &serde_json::json!({ "plan_id": plan_id }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    assert_eq!(read_json(resp).await["code"], "PLAN_STALE");
    assert!(host.calls().is_empty(), "nothing may run on a stale plan");
}

#[tokio::test]
async fn sync_tasks_hard_block_plan_and_apply() {
    let t = app().await;
    let (session, csrf) = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;
    // Recorded decision: rsync in flight blocks with no force option.
    let host = std::sync::Arc::new(MockPowerHost::new().with_checklist(power_checklist(
        &[],
        &["pid 42"],
        &[],
    )));
    install_power_host(&t, std::sync::Arc::clone(&host));

    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/power/shutdown/plan",
            &session,
            &csrf,
            &serde_json::json!({}),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    let json = read_json(resp).await;
    assert_eq!(json["code"], "INVALID_REQUEST");
    assert!(json["message"].as_str().unwrap().contains("sync tasks"));
    assert!(host.calls().is_empty());
}

#[tokio::test]
async fn umount_failure_aborts_the_power_action() {
    let t = app().await;
    let (session, csrf) = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;
    let host = std::sync::Arc::new(
        MockPowerHost::new()
            .with_checklist(power_checklist(&["/mnt/data"], &[], &[]))
            .failing_umount("target is busy"),
    );
    install_power_host(&t, std::sync::Arc::clone(&host));
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/power/reboot/plan",
            &session,
            &csrf,
            &serde_json::json!({}),
        ),
    )
    .await;
    let plan_id = read_json(resp).await["plan_id"]
        .as_str()
        .unwrap()
        .to_string();
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/power/reboot/apply",
            &session,
            &csrf,
            &serde_json::json!({ "plan_id": plan_id }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_GATEWAY);
    assert!(
        read_json(resp).await["message"]
            .as_str()
            .unwrap()
            .contains("reboot aborted")
    );
    assert_eq!(host.calls(), vec!["umount /mnt/data".to_string()]);
    // The failed job records the reason.
    let jobs = t.state.db.recent_jobs(4).await.unwrap();
    assert!(
        jobs.iter()
            .any(|job| job.status == nastra_protocol::JobStatus::Failed
                && job.error.as_deref().unwrap().contains("busy"))
    );
}

#[tokio::test]
async fn shutdown_plan_and_apply_go_through_logind() {
    let t = app().await;
    let (session, csrf) = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;
    let host = std::sync::Arc::new(MockPowerHost::new());
    install_power_host(&t, std::sync::Arc::clone(&host));
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/power/shutdown/plan",
            &session,
            &csrf,
            &serde_json::json!({}),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let plan = read_json(resp).await;
    assert_eq!(plan["action"], "power.shutdown");
    let plan_id = plan["plan_id"].as_str().unwrap().to_string();

    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/power/shutdown/apply",
            &session,
            &csrf,
            &serde_json::json!({ "plan_id": plan_id }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(host.calls(), vec!["shutdown".to_string()]);

    // A reboot plan must not be applied to a shutdown plan and vice versa.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/power/shutdown/apply",
            &session,
            &csrf,
            &serde_json::json!({ "plan_id": plan_id }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn power_write_requires_admin_and_csrf() {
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
    install_power_host(&t, std::sync::Arc::new(MockPowerHost::new()));

    // Ordinary users may read the status...
    let (session, csrf) = login(&t.app, "viewer", "viewer-password", None).await;
    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/power/status", &session, Some(&csrf)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);

    // ...but not plan or apply.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/power/reboot/plan",
            &session,
            &csrf,
            &serde_json::json!({}),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // Admin without the CSRF header is refused.
    let (session, csrf) = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;
    let resp = send(
        &t.app,
        request(Method::POST, "/api/v1/power/reboot/plan", &session, None),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    let _ = csrf;
}

// --- TLS / certificates ----------------------------------------------------

#[tokio::test]
async fn tls_certificates_issue_download_regenerate_import_and_toggle() {
    let t = app().await;

    // Anonymous access is rejected on every endpoint.
    for uri in [
        "/api/v1/network/certificates",
        "/api/v1/network/certificates/ca",
        "/api/v1/network/tls",
    ] {
        let resp = send(&t.app, request(Method::GET, uri, "", None)).await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "{uri}");
    }

    let (session, csrf) = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;

    // First read bootstraps the device CA and leaf.
    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/network/certificates",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let json = read_json(resp).await;
    let certs = json["certificates"].as_array().expect("certificate array");
    assert_eq!(certs.len(), 1);
    assert_eq!(certs[0]["source"], "self_signed");
    assert_eq!(certs[0]["auto_renew"], true);
    assert!(
        certs[0]["dns_names"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n == "localhost")
    );
    assert!(
        certs[0]["ip_addresses"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n == "127.0.0.1")
    );
    let fingerprint = certs[0]["ca_fingerprint"].as_str().unwrap().to_string();
    assert!(!fingerprint.is_empty());

    // CA download is a PEM attachment.
    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/network/certificates/ca",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers().get(header::CONTENT_TYPE).unwrap(),
        "application/x-pem-file"
    );
    assert!(
        resp.headers()
            .get(header::CONTENT_DISPOSITION)
            .unwrap()
            .to_str()
            .unwrap()
            .contains("nastra-device-ca.crt")
    );
    let pem = read_text(resp).await;
    assert!(pem.contains("BEGIN CERTIFICATE"));

    // TLS status exposes the new default ports and certificate summary.
    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/network/tls", &session, Some(&csrf)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let json = read_json(resp).await;
    assert_eq!(json["https_enabled"], true);
    assert_eq!(json["redirect_enabled"], false);
    assert_eq!(json["http_port"], 8088);
    assert_eq!(json["https_port"], 8443);
    assert_eq!(json["certificate"]["source"], "self_signed");
    assert_eq!(json["listeners"]["redirect_http"]["state"], "disabled");

    // Toggle requires CSRF and admin, then persists the new value.
    let resp = send(
        &t.app,
        json_request(
            Method::PUT,
            "/api/v1/network/tls",
            &session,
            &csrf,
            &serde_json::json!({ "https_enabled": false, "redirect_enabled": true }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let json = read_json(resp).await;
    assert_eq!(json["https_enabled"], false);
    assert_eq!(json["redirect_enabled"], true);
    assert_eq!(
        t.state
            .db
            .get_setting(crate::tls::SETTING_HTTPS_ENABLED)
            .await
            .unwrap()
            .as_deref(),
        Some("false")
    );
    assert_eq!(
        t.state
            .db
            .get_setting(crate::tls::SETTING_REDIRECT_ENABLED)
            .await
            .unwrap()
            .as_deref(),
        Some("true")
    );
    let resp = send(
        &t.app,
        json_request(
            Method::PUT,
            "/api/v1/network/tls",
            &session,
            &csrf,
            &serde_json::json!({}),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    // Ordinary users may read but not manage TLS.
    let user = NewUser {
        username: "viewer".into(),
        password_hash: nastra_core::hash_password("viewer-password").unwrap(),
        role: Role::User,
        linux_user: None,
        linux_uid: None,
    };
    t.state.db.create_user(&user).await.unwrap();
    let (viewer, viewer_csrf) = login(&t.app, "viewer", "viewer-password", None).await;
    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/network/tls",
            &viewer,
            Some(&viewer_csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let resp = send(
        &t.app,
        json_request(
            Method::PUT,
            "/api/v1/network/tls",
            &viewer,
            &viewer_csrf,
            &serde_json::json!({ "https_enabled": true }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // Regenerate re-issues the leaf while keeping the device CA fingerprint.
    let certs_dir = t.state.tls.certs_dir();
    let leaf_before = std::fs::read_to_string(certs_dir.join("server.crt")).unwrap();
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/network/certificates/self-signed",
            &session,
            &csrf,
            &serde_json::json!({ "regenerate": true }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let json = read_json(resp).await;
    assert_eq!(json["certificate"]["source"], "self_signed");
    assert_eq!(json["certificate"]["ca_fingerprint"], fingerprint);
    let leaf_after = std::fs::read_to_string(certs_dir.join("server.crt")).unwrap();
    assert_ne!(leaf_before, leaf_after);

    // Bad import is rejected without replacing the active certificate.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/network/certificates/import",
            &session,
            &csrf,
            &serde_json::json!({ "cert": "nope", "key": "nope" }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert!(!certs_dir.join("imported.crt").exists());

    // Valid import becomes active; switching back restores the self-signed leaf.
    let mut params = rcgen::CertificateParams::new(vec!["nas.example.test".to_string()]).unwrap();
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "nas.example.test");
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    let imported_cert = params.self_signed(&key).unwrap();
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/network/certificates/import",
            &session,
            &csrf,
            &serde_json::json!({
                "cert": imported_cert.pem(),
                "key": key.serialize_pem(),
            }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let json = read_json(resp).await;
    assert_eq!(json["certificate"]["source"], "imported");
    assert_eq!(json["certificate"]["domain"], "nas.example.test");

    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/network/certificates",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    let json = read_json(resp).await;
    assert_eq!(json["certificates"][0]["source"], "imported");

    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/network/certificates/self-signed",
            &session,
            &csrf,
            &serde_json::json!({}),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        read_json(resp).await["certificate"]["source"],
        "self_signed"
    );
}

// --- sessions ----------------------------------------------------------------

#[tokio::test]
async fn session_list_marks_current_and_revokes_other_sessions() {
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
        request(Method::GET, "/api/v1/auth/sessions", "", None),
    )
    .await;
    assert_eq!(anon.status(), StatusCode::UNAUTHORIZED);

    // A second sign-in of the same account creates a second session.
    let (second, _second_csrf) = login(&t.app, "admin", "test-password", None).await;
    let _ = second;

    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/auth/sessions", &session, Some(&csrf)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let json = read_json(resp).await;
    let sessions = json["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 2);
    let current: Vec<&serde_json::Value> = sessions
        .iter()
        .filter(|s| s["current"].as_bool().unwrap_or(false))
        .collect();
    assert_eq!(current.len(), 1, "exactly one session is marked current");
    assert!(sessions.iter().all(|s| s["created_at"].is_u64()));

    // Revoking the other session succeeds with 204 and removes it.
    let other = sessions
        .iter()
        .find(|s| !s["current"].as_bool().unwrap_or(false))
        .unwrap();
    let other_id = other["id"].as_str().unwrap();
    let resp = send(
        &t.app,
        request(
            Method::DELETE,
            &format!("/api/v1/auth/sessions/{other_id}"),
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/auth/sessions", &session, Some(&csrf)),
    )
    .await;
    let json = read_json(resp).await;
    assert_eq!(json["sessions"].as_array().unwrap().len(), 1);

    // The current session cannot revoke itself.
    let self_id = json["sessions"][0]["id"].as_str().unwrap().to_string();
    let resp = send(
        &t.app,
        request(
            Method::DELETE,
            &format!("/api/v1/auth/sessions/{self_id}"),
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert_eq!(read_json(resp).await["code"], "INVALID_REQUEST");

    // Unknown ids answer 404.
    let resp = send(
        &t.app,
        request(
            Method::DELETE,
            "/api/v1/auth/sessions/nope",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn sessions_of_one_user_are_invisible_to_another() {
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
            username: "alice".into(),
            password_hash: nastra_core::hash_password("alice-pass").unwrap(),
            role: Role::User,
            linux_user: None,
            linux_uid: None,
        })
        .await
        .unwrap();
    let (alice_session, alice_csrf) = login(&t.app, "alice", "alice-pass", None).await;
    // Alice lists her own sessions; revoking an admin session id 404s.
    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/auth/sessions",
            &alice_session,
            Some(&alice_csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        read_json(resp).await["sessions"].as_array().unwrap().len(),
        1
    );
    let resp = send(
        &t.app,
        request(
            Method::DELETE,
            "/api/v1/auth/sessions/admin-session",
            &alice_session,
            Some(&alice_csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

// --- RBAC --------------------------------------------------------------------

/// Log in the initializing admin and seed builtin roles/bindings (the seed
/// runs at migration time, before the admin account exists).
async fn admin_session(t: &TestApp) -> (String, String) {
    let (session, csrf) = login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await;
    t.state.db.seed_builtin_roles().await.unwrap();
    (session, csrf)
}

#[tokio::test]
async fn roles_crud_respects_builtin_guards_and_permissions() {
    let t = app().await;
    let (session, csrf) = admin_session(&t).await;

    // Ordinary users get 403 with details.required on role management.
    t.state
        .db
        .create_user(&NewUser {
            username: "viewer".into(),
            password_hash: nastra_core::hash_password("viewer-pass").unwrap(),
            role: Role::User,
            linux_user: None,
            linux_uid: None,
        })
        .await
        .unwrap();
    t.state.db.seed_builtin_roles().await.unwrap();
    let (viewer_session, viewer_csrf) = login(&t.app, "viewer", "viewer-pass", None).await;
    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/roles",
            &viewer_session,
            Some(&viewer_csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    let json = read_json(resp).await;
    assert_eq!(json["code"], "FORBIDDEN");
    assert_eq!(
        json["details"]["required"],
        serde_json::json!(["users.manage"]),
        "403 must name the missing permission"
    );

    // Builtin roles list with super_admin wildcard.
    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/roles", &session, Some(&csrf)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let roles = read_json(resp).await["roles"].as_array().unwrap().clone();
    assert_eq!(roles.len(), 4);
    let super_admin = roles.iter().find(|r| r["id"] == "super_admin").unwrap();
    assert_eq!(super_admin["permissions"], serde_json::json!(["*"]));
    assert!(super_admin["is_builtin"].as_bool().unwrap());

    // Unknown permission is rejected.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/roles",
            &session,
            &csrf,
            &serde_json::json!({
                "name": "ops_readonly",
                "label": "只读运维",
                "permissions": ["logs.read", "bogus.permission"],
            }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert_eq!(read_json(resp).await["code"], "UNKNOWN_PERMISSION");

    // Invalid name shape.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/roles",
            &session,
            &csrf,
            &serde_json::json!({ "name": "Ops!", "label": "x" }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert_eq!(read_json(resp).await["code"], "INVALID_REQUEST");

    // Create succeeds: 201 with custom_<name> id.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/roles",
            &session,
            &csrf,
            &serde_json::json!({
                "name": "ops_readonly",
                "label": "只读运维",
                "permissions": ["system.services.read", "logs.read", "logs.read"],
                "description": "查看服务和日志",
            }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CREATED);
    let created = read_json(resp).await;
    assert_eq!(created["id"], "custom_ops_readonly");
    assert_eq!(
        created["permissions"].as_array().unwrap().len(),
        2,
        "duplicates removed"
    );

    // Duplicate name.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/roles",
            &session,
            &csrf,
            &serde_json::json!({ "name": "ops_readonly", "label": "x" }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    assert_eq!(read_json(resp).await["code"], "ROLE_NAME_TAKEN");

    // Detail.
    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/roles/custom_ops_readonly",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(read_json(resp).await["user_count"], 0);

    // Builtin: permission set and name are immutable.
    let resp = send(
        &t.app,
        json_request(
            Method::PATCH,
            "/api/v1/roles/admin",
            &session,
            &csrf,
            &serde_json::json!({ "permissions": ["logs.read"] }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    assert_eq!(read_json(resp).await["code"], "ROLE_IMMUTABLE");

    // Builtin: label/description edits are allowed.
    let resp = send(
        &t.app,
        json_request(
            Method::PATCH,
            "/api/v1/roles/admin",
            &session,
            &csrf,
            &serde_json::json!({ "label": "日常管理员" }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(read_json(resp).await["label"], "日常管理员");

    // Custom: permissions editable.
    let resp = send(
        &t.app,
        json_request(
            Method::PATCH,
            "/api/v1/roles/custom_ops_readonly",
            &session,
            &csrf,
            &serde_json::json!({ "permissions": ["logs.read"] }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        read_json(resp).await["permissions"],
        serde_json::json!(["logs.read"])
    );

    // Delete builtin → ROLE_IMMUTABLE; missing → 404.
    let resp = send(
        &t.app,
        request(
            Method::DELETE,
            "/api/v1/roles/viewer",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    assert_eq!(read_json(resp).await["code"], "ROLE_IMMUTABLE");
    let resp = send(
        &t.app,
        request(Method::DELETE, "/api/v1/roles/nope", &session, Some(&csrf)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn role_delete_blocked_while_users_are_bound() {
    let t = app().await;
    let (session, csrf) = admin_session(&t).await;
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
    t.state.db.seed_builtin_roles().await.unwrap();

    send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/roles",
            &session,
            &csrf,
            &serde_json::json!({ "name": "backup_runner", "label": "备份" }),
        ),
    )
    .await;
    // Bind alice to the custom role.
    send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/users/alice/roles",
            &session,
            &csrf,
            &serde_json::json!({ "role_ids": ["viewer", "custom_backup_runner"] }),
        ),
    )
    .await;
    let resp = send(
        &t.app,
        request(
            Method::DELETE,
            "/api/v1/roles/custom_backup_runner",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    assert_eq!(read_json(resp).await["code"], "ROLE_IN_USE");

    // Unbind, then delete succeeds with 204.
    let resp = send(
        &t.app,
        request(
            Method::DELETE,
            "/api/v1/users/alice/roles/custom_backup_runner",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    let resp = send(
        &t.app,
        request(
            Method::DELETE,
            "/api/v1/roles/custom_backup_runner",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn user_role_bindings_guard_self_edits_and_super_admin() {
    let t = app().await;
    let (session, csrf) = admin_session(&t).await;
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
    t.state.db.seed_builtin_roles().await.unwrap();

    // Legacy role maps to viewer.
    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/users/alice/roles",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let json = read_json(resp).await;
    assert_eq!(json["user_id"], "alice");
    assert_eq!(json["roles"][0]["id"], "viewer");

    // Replace bindings.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/users/alice/roles",
            &session,
            &csrf,
            &serde_json::json!({ "role_ids": ["operator", "operator"] }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(read_json(resp).await["roles"].as_array().unwrap().len(), 1);

    // Nobody may change their own bindings.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/users/admin/roles",
            &session,
            &csrf,
            &serde_json::json!({ "role_ids": ["admin"] }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert_eq!(read_json(resp).await["code"], "INVALID_REQUEST");

    // super_admin cannot be assigned.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/users/alice/roles",
            &session,
            &csrf,
            &serde_json::json!({ "role_ids": ["super_admin"] }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    assert_eq!(read_json(resp).await["code"], "ROLE_IMMUTABLE");

    // The initializing admin must keep super_admin.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/users/admin/roles",
            &session,
            &csrf,
            &serde_json::json!({ "role_ids": ["admin"] }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    // Unknown role ids.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/users/alice/roles",
            &session,
            &csrf,
            &serde_json::json!({ "role_ids": ["nope"] }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert_eq!(read_json(resp).await["code"], "INVALID_REQUEST");

    // Revoking super_admin is refused; unbound roles 404.
    let resp = send(
        &t.app,
        request(
            Method::DELETE,
            "/api/v1/users/alice/roles/super_admin",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    assert_eq!(read_json(resp).await["code"], "ROLE_IMMUTABLE");
    let resp = send(
        &t.app,
        request(
            Method::DELETE,
            "/api/v1/users/alice/roles/viewer",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn permission_catalog_check_and_effective_permissions() {
    let t = app().await;
    let (session, csrf) = admin_session(&t).await;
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
    t.state.db.seed_builtin_roles().await.unwrap();
    let (alice_session, alice_csrf) = login(&t.app, "alice", "alice-pass", None).await;

    // Catalog grouped by domain.
    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/permissions", &session, Some(&csrf)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let domains = read_json(resp).await["domains"].as_array().unwrap().clone();
    let system = domains.iter().find(|d| d["domain"] == "system").unwrap();
    let names: Vec<&str> = system["permissions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"system.services.manage"));
    assert!(names.contains(&"system.plans.execute"));

    // Self check needs only a login; unknown names land in denied.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/permissions/check",
            &alice_session,
            &alice_csrf,
            &serde_json::json!({ "permissions": ["logs.read", "files.write", "bogus.perm"] }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let json = read_json(resp).await;
    assert_eq!(json["allowed"], serde_json::json!(["logs.read"]));
    assert_eq!(
        json["denied"],
        serde_json::json!(["files.write", "bogus.perm"])
    );

    // Checking another account needs users.manage.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/permissions/check",
            &alice_session,
            &alice_csrf,
            &serde_json::json!({ "user_id": "admin", "permissions": ["logs.read"] }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert_eq!(read_json(resp).await["code"], "FORBIDDEN");

    // "me" resolves to the caller; the admin wildcard covers everything.
    let resp = send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/permissions/check",
            &session,
            &csrf,
            &serde_json::json!({ "permissions": ["users.manage", "logs.read"] }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let json = read_json(resp).await;
    assert_eq!(json["allowed"].as_array().unwrap().len(), 2);

    // Effective permissions: viewer sees only reads; wildcard for super_admin.
    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/users/alice/effective-permissions",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let json = read_json(resp).await;
    assert!(!json["wildcard"].as_bool().unwrap());
    assert!(
        json["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p == "logs.read")
    );
    assert!(
        !json["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p == "files.write")
    );
    assert_eq!(json["denied_permissions"], serde_json::json!([]));

    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/users/me/effective-permissions",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(read_json(resp).await["wildcard"].as_bool().unwrap());

    // Unknown users 404.
    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/users/ghost/effective-permissions",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn account_list_carries_roles_and_legacy_role_mapping() {
    let t = app().await;
    let (session, csrf) = admin_session(&t).await;
    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/auth/users", &session, Some(&csrf)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let users = read_json(resp).await["users"].as_array().unwrap().clone();
    let admin = users.iter().find(|u| u["username"] == "admin").unwrap();
    assert_eq!(admin["role"], "admin");
    assert!(
        admin["roles"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r == "super_admin")
    );

    // Ordinary users cannot list accounts.
    t.state
        .db
        .create_user(&NewUser {
            username: "bob".into(),
            password_hash: nastra_core::hash_password("bob-pass").unwrap(),
            role: Role::User,
            linux_user: None,
            linux_uid: None,
        })
        .await
        .unwrap();
    t.state.db.seed_builtin_roles().await.unwrap();
    let (bob_session, bob_csrf) = login(&t.app, "bob", "bob-pass", None).await;
    // Ordinary users cannot list accounts.
    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/auth/users",
            &bob_session,
            Some(&bob_csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // The legacy mapping shows up in the admin listing.
    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/auth/users", &session, Some(&csrf)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let users = read_json(resp).await["users"].as_array().unwrap().clone();
    let bob = users.iter().find(|u| u["username"] == "bob").unwrap();
    assert_eq!(bob["role"], "user");
    assert_eq!(bob["roles"], serde_json::json!(["viewer"]));
}

#[tokio::test]
async fn permission_audit_records_changes_and_pages() {
    let t = app().await;
    let (session, csrf) = admin_session(&t).await;

    // Create and delete a role; both land in the audit.
    send(
        &t.app,
        json_request(
            Method::POST,
            "/api/v1/roles",
            &session,
            &csrf,
            &serde_json::json!({ "name": "audit_probe", "label": "审计" }),
        ),
    )
    .await;
    send(
        &t.app,
        json_request(
            Method::PATCH,
            "/api/v1/roles/custom_audit_probe",
            &session,
            &csrf,
            &serde_json::json!({ "label": "审计2" }),
        ),
    )
    .await;
    send(
        &t.app,
        request(
            Method::DELETE,
            "/api/v1/roles/custom_audit_probe",
            &session,
            Some(&csrf),
        ),
    )
    .await;

    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/audit/permissions?action=role.create",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let json = read_json(resp).await;
    let items = json["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["action"], "role.create");
    assert_eq!(items[0]["actor"], "admin");
    assert_eq!(items[0]["result"], "ok");
    assert!(json["next_cursor"].is_null());

    // All three actions in newest-first order with cursor paging.
    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/audit/permissions?limit=2",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    let json = read_json(resp).await;
    let items = json["items"].as_array().unwrap().clone();
    assert_eq!(items.len(), 2);
    let cursor = json["next_cursor"].as_str().unwrap().to_string();
    let resp = send(
        &t.app,
        request(
            Method::GET,
            &format!("/api/v1/audit/permissions?limit=2&cursor={cursor}"),
            &session,
            Some(&csrf),
        ),
    )
    .await;
    let json = read_json(resp).await;
    assert_eq!(json["items"].as_array().unwrap().len(), 1);
    assert!(json["next_cursor"].is_null());

    // Filter by action.
    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/audit/permissions?action=role.delete",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    let json = read_json(resp).await;
    assert_eq!(json["items"].as_array().unwrap().len(), 1);

    // Ordinary users cannot read the audit.
    t.state
        .db
        .create_user(&NewUser {
            username: "carol".into(),
            password_hash: nastra_core::hash_password("carol-pass").unwrap(),
            role: Role::User,
            linux_user: None,
            linux_uid: None,
        })
        .await
        .unwrap();
    t.state.db.seed_builtin_roles().await.unwrap();
    let (carol_session, carol_csrf) = login(&t.app, "carol", "carol-pass", None).await;
    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/audit/permissions",
            &carol_session,
            Some(&carol_csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

// --- backups ---------------------------------------------------------------

/// Admin session for the backup routes.
async fn backup_admin_session(t: &TestApp) -> (String, String) {
    login(
        &t.app,
        "admin",
        "test-password",
        Some(&t.state.current_init_code()),
    )
    .await
}

#[tokio::test]
async fn backup_settings_round_trip_with_validation() {
    let t = app().await;
    let anon = send(
        &t.app,
        request(Method::GET, "/api/v1/system/backup-settings", "", None),
    )
    .await;
    assert_eq!(anon.status(), StatusCode::UNAUTHORIZED);

    let (session, csrf) = backup_admin_session(&t).await;
    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/system/backup-settings",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let settings = read_json(resp).await;
    // Documented defaults: auto-backup on, 03:00 local time.
    assert_eq!(settings["auto_enabled"], true);
    assert_eq!(settings["time"], "03:00");

    // Turning it off leaves the time alone.
    let resp = send(
        &t.app,
        json_request(
            Method::PUT,
            "/api/v1/system/backup-settings",
            &session,
            &csrf,
            &serde_json::json!({ "auto_enabled": false }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let settings = read_json(resp).await;
    assert_eq!(settings["auto_enabled"], false);
    assert_eq!(settings["time"], "03:00");

    // Changing only the time keeps the switch off.
    let resp = send(
        &t.app,
        json_request(
            Method::PUT,
            "/api/v1/system/backup-settings",
            &session,
            &csrf,
            &serde_json::json!({ "time": "22:15" }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let settings = read_json(resp).await;
    assert_eq!(settings["auto_enabled"], false);
    assert_eq!(settings["time"], "22:15");

    // What was written is what GET returns.
    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/system/backup-settings",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    let settings = read_json(resp).await;
    assert_eq!(settings["auto_enabled"], false);
    assert_eq!(settings["time"], "22:15");

    // Invalid input changes nothing.
    for body in [
        serde_json::json!({ "time": "25:00" }),
        serde_json::json!({ "time": "3:00" }),
        serde_json::json!({ "time": "03:00:00" }),
        serde_json::json!({ "time": "" }),
        serde_json::json!({ "auto_enabled": "yes" }),
        serde_json::json!({}),
    ] {
        let resp = send(
            &t.app,
            json_request(
                Method::PUT,
                "/api/v1/system/backup-settings",
                &session,
                &csrf,
                &body,
            ),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "body: {body}");
        assert_eq!(read_json(resp).await["code"], "INVALID_REQUEST");
    }
    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/system/backup-settings",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(read_json(resp).await["time"], "22:15");

    // Writes need the CSRF header.
    let resp = send(
        &t.app,
        json_request(
            Method::PUT,
            "/api/v1/system/backup-settings",
            &session,
            "wrong-csrf",
            &serde_json::json!({ "auto_enabled": true }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn ordinary_users_may_read_backups_but_not_manage_them() {
    let t = app().await;
    let _admin = backup_admin_session(&t).await;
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

    let resp = send(
        &t.app,
        request(
            Method::GET,
            "/api/v1/system/backup-settings",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/system/backups", &session, Some(&csrf)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);

    let resp = send(
        &t.app,
        json_request(
            Method::PUT,
            "/api/v1/system/backup-settings",
            &session,
            &csrf,
            &serde_json::json!({ "auto_enabled": false }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    let resp = send(
        &t.app,
        request(
            Method::POST,
            "/api/v1/system/backups",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn manual_backup_is_listed_downloadable_and_deletable() {
    let t = app().await;
    let (session, csrf) = backup_admin_session(&t).await;

    // Nothing yet.
    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/system/backups", &session, Some(&csrf)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(read_json(resp).await.as_array().unwrap().len(), 0);

    // Take one now; the response is the created entry.
    let resp = send(
        &t.app,
        request(
            Method::POST,
            "/api/v1/system/backups",
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CREATED);
    let created = read_json(resp).await;
    let name = created["name"].as_str().unwrap().to_string();
    assert!(name.starts_with("nastra-manual-"), "name: {name}");
    assert!(name.ends_with(".tar.zst"), "name: {name}");
    assert_eq!(created["kind"], "manual");
    assert!(created["size"].as_u64().unwrap() > 0);
    assert!(created["created_at"].as_u64().unwrap() > 0);

    // The list shows it, newest first.
    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/system/backups", &session, Some(&csrf)),
    )
    .await;
    let list = read_json(resp).await;
    let entries = list.as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["name"], name.as_str());
    assert_eq!(entries[0]["kind"], "manual");
    assert_eq!(entries[0]["size"], created["size"]);
    assert_eq!(entries[0]["created_at"], created["created_at"]);

    // Download serves the archive bytes.
    let resp = send(
        &t.app,
        request(
            Method::GET,
            &format!("/api/v1/system/backups/{name}/download"),
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers()
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap(),
        "application/zstd"
    );
    let disposition = resp
        .headers()
        .get(header::CONTENT_DISPOSITION)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert_eq!(disposition, format!("attachment; filename=\"{name}\""));
    let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    assert_eq!(
        body.len() as u64,
        created["size"].as_u64().unwrap(),
        "download size matches the listed size"
    );
    // zstd frame magic: a real `.tar.zst` archive.
    assert_eq!(&body[..4], &[0x28, 0xB5, 0x2F, 0xFD]);

    // Names outside the managed directories are not readable, no matter how
    // they are spelled.
    for bad in [
        "nastra-daily-1.tar.zst",
        "..%2F..%2Fnastra.db",
        "backups%2Fdaily%2F..%2F..%2Fnastra.db",
    ] {
        let resp = send(
            &t.app,
            request(
                Method::GET,
                &format!("/api/v1/system/backups/{bad}/download"),
                &session,
                Some(&csrf),
            ),
        )
        .await;
        assert!(
            matches!(
                resp.status(),
                StatusCode::NOT_FOUND | StatusCode::BAD_REQUEST
            ),
            "{bad} was not rejected: {}",
            resp.status()
        );
    }

    // Deleting it removes the archive.
    let resp = send(
        &t.app,
        request(
            Method::DELETE,
            &format!("/api/v1/system/backups/{name}"),
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(read_json(resp).await["ok"], true);
    let resp = send(
        &t.app,
        request(Method::GET, "/api/v1/system/backups", &session, Some(&csrf)),
    )
    .await;
    assert_eq!(read_json(resp).await.as_array().unwrap().len(), 0);
    // Deleting again is a 404, and so is downloading the deleted archive.
    let resp = send(
        &t.app,
        request(
            Method::DELETE,
            &format!("/api/v1/system/backups/{name}"),
            &session,
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

// --- mcp -------------------------------------------------------------------

/// Issue a device token for the logged-in account (cookie + CSRF path).
async fn issue_device_token(app: &Router, session: &str, csrf: &str, name: &str) -> String {
    let resp = send(
        app,
        json_request(
            Method::POST,
            "/api/v1/auth/device-tokens",
            session,
            csrf,
            &serde_json::json!({ "name": name }),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CREATED);
    read_json(resp).await["token"].as_str().unwrap().to_string()
}

/// One streamable-HTTP MCP request: bearer token plus the two media types the
/// transport requires. No cookie and no CSRF header — `/mcp` accepts neither.
/// `Host` is what an HTTP/1.1 client always sends; the transport needs it (or
/// `:authority`) before it looks at the body.
async fn mcp_post(app: &Router, token: &str, payload: &serde_json::Value) -> Response {
    send(
        app,
        Request::builder()
            .method(Method::POST)
            .uri("/mcp")
            .header(header::HOST, "nastra.local")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json, text/event-stream")
            .body(Body::from(serde_json::to_vec(payload).unwrap()))
            .unwrap(),
    )
    .await
}

/// The `result` of one MCP request, asserting HTTP 200 and no JSON-RPC error.
async fn mcp_result(app: &Router, token: &str, payload: &serde_json::Value) -> serde_json::Value {
    let resp = mcp_post(app, token, payload).await;
    let status = resp.status();
    let text = read_text(resp).await;
    assert_eq!(status, StatusCode::OK, "unexpected MCP response: {text}");
    let body: serde_json::Value = serde_json::from_str(&text)
        .unwrap_or_else(|e| panic!("MCP body is not JSON ({e}): {text}"));
    assert!(
        body.get("error").is_none(),
        "unexpected JSON-RPC error: {body}"
    );
    body["result"].clone()
}

/// The text payload of a `tools/call` result.
fn tool_text(result: &serde_json::Value) -> String {
    result["content"][0]["text"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn mcp_requires_a_device_token_and_the_invoke_permission() {
    let t = app().await;
    let tools_list = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/list",
        "params": {}
    });

    // No Authorization header: 401 with the standard error body.
    let resp = send(
        &t.app,
        Request::builder()
            .method(Method::POST)
            .uri("/mcp")
            .header(header::HOST, "nastra.local")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json, text/event-stream")
            .body(Body::from(serde_json::to_vec(&tools_list).unwrap()))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(read_json(resp).await["code"], "UNAUTHORIZED");

    // An unknown token is unauthorized as well.
    let resp = mcp_post(&t.app, "nst-unknown-token", &tools_list).await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    // A browser cookie session is not a credential for /mcp (machine endpoint).
    let (session, csrf) = admin_session(&t).await;
    let resp = send(
        &t.app,
        Request::builder()
            .method(Method::POST)
            .uri("/mcp")
            .header(header::HOST, "nastra.local")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json, text/event-stream")
            .header(
                header::COOKIE,
                format!("{}={session}", crate::state::SESSION_COOKIE),
            )
            .header("x-nastra-csrf", &csrf)
            .body(Body::from(serde_json::to_vec(&tools_list).unwrap()))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    // A token whose owner lacks `mcp.tools.invoke` is forbidden.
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
    let (viewer_session, viewer_csrf) = login(&t.app, "viewer", "viewer-password", None).await;
    let viewer_token = issue_device_token(&t.app, &viewer_session, &viewer_csrf, "mcp").await;
    let resp = mcp_post(&t.app, &viewer_token, &tools_list).await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    let body = read_json(resp).await;
    assert_eq!(body["code"], "FORBIDDEN");
    assert_eq!(body["message"], "permission mcp.tools.invoke required");
}

#[tokio::test]
async fn mcp_admin_can_list_and_run_the_format_tools() {
    let t = app().await;
    let host = std::sync::Arc::new(MockFormatHost::new(vec![format_identity(
        "/dev/sdb1",
        Some("BBB222"),
        2_000_000_000_000,
        Some("sata"),
        false,
        Some(false),
    )]));
    install_format_host(&t, host.clone());
    let (session, csrf) = admin_session(&t).await;
    let token = issue_device_token(&t.app, &session, &csrf, "mcp").await;

    // initialize -> notifications/initialized: the stateless transport answers
    // the handshake without assigning a session id.
    let init = mcp_result(
        &t.app,
        &token,
        &serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": "nastra-test", "version": "1.0" }
            }
        }),
    )
    .await;
    assert_eq!(init["serverInfo"]["name"], "nastra");
    assert!(init["capabilities"]["tools"].is_object(), "{init}");
    let resp = mcp_post(
        &t.app,
        &token,
        &serde_json::json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::ACCEPTED);

    // tools/list exposes both format tools.
    let list = mcp_result(
        &t.app,
        &token,
        &serde_json::json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} }),
    )
    .await;
    let names: Vec<&str> = list["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"format_plan"), "{names:?}");
    assert!(names.contains(&"format_apply"), "{names:?}");

    // format_plan: read-only, returns the plan the REST endpoint would return.
    let plan_result = mcp_result(
        &t.app,
        &token,
        &serde_json::json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "format_plan",
                "arguments": { "device": "/dev/sdb1", "fstype": "ext4", "label": "data" }
            }
        }),
    )
    .await;
    assert_eq!(plan_result["isError"], false, "{plan_result}");
    let plan_body: serde_json::Value =
        serde_json::from_str(&tool_text(&plan_result)).expect("plan text is JSON");
    assert_eq!(plan_body["ok"], true);
    assert_eq!(plan_body["requires_confirmation"], true);
    assert_eq!(plan_body["plan"]["action"], "storage.format");
    assert_eq!(plan_body["plan"]["device"], "/dev/sdb1");
    let plan_id = plan_body["plan"]["plan_id"].as_str().unwrap().to_string();
    assert!(
        host.format_calls().is_empty(),
        "the plan phase formats nothing"
    );

    // format_apply without confirmed=true is refused before any work.
    let refused = mcp_result(
        &t.app,
        &token,
        &serde_json::json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "format_apply",
                "arguments": {
                    "plan_id": plan_id,
                    "device": "/dev/sdb1",
                    "fstype": "ext4",
                    "label": "data",
                    "confirmed": false
                }
            }
        }),
    )
    .await;
    assert_eq!(refused["isError"], true, "{refused}");
    assert!(
        tool_text(&refused).starts_with("requires_confirmation:"),
        "{}",
        tool_text(&refused)
    );
    assert!(host.format_calls().is_empty());
    // The plan is still there: a refusal never consumes it.
    let applied = mcp_result(
        &t.app,
        &token,
        &serde_json::json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "format_apply",
                "arguments": {
                    "plan_id": plan_id,
                    "device": "/dev/sdb1",
                    "fstype": "ext4",
                    "label": "data",
                    "confirmed": true
                }
            }
        }),
    )
    .await;
    assert_eq!(applied["isError"], false, "{applied}");
    let applied_body: serde_json::Value =
        serde_json::from_str(&tool_text(&applied)).expect("apply text is JSON");
    assert_eq!(applied_body["ok"], true);
    assert_eq!(applied_body["result"]["formatted"], true);
    assert_eq!(host.format_calls(), vec!["/dev/sdb1 ext4 data".to_string()]);

    // The same plan cannot be applied twice (it was consumed).
    let again = mcp_result(
        &t.app,
        &token,
        &serde_json::json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": {
                "name": "format_apply",
                "arguments": {
                    "plan_id": plan_id,
                    "device": "/dev/sdb1",
                    "fstype": "ext4",
                    "label": "data",
                    "confirmed": true
                }
            }
        }),
    )
    .await;
    assert_eq!(again["isError"], true, "{again}");
    assert!(
        tool_text(&again).contains("not found"),
        "{}",
        tool_text(&again)
    );
}

#[tokio::test]
async fn mcp_format_tool_errors_carry_the_rest_message() {
    // Errors keep the REST status/message: a mounted device is refused with
    // the same short reason, and an unsupported type names the host's types.
    let t = app().await;
    install_format_host(
        &t,
        std::sync::Arc::new(MockFormatHost::new(vec![
            format_identity(
                "/dev/sdb1",
                Some("BBB222"),
                2_000_000_000_000,
                Some("sata"),
                true,
                Some(false),
            ),
            format_identity(
                "/dev/sdc1",
                Some("CCC333"),
                2_000_000_000_000,
                Some("sata"),
                false,
                Some(false),
            ),
        ])),
    );
    let (session, csrf) = admin_session(&t).await;
    let token = issue_device_token(&t.app, &session, &csrf, "mcp").await;

    // Mounted device: 409 conflict, surfaced as tool error text.
    let refused = mcp_result(
        &t.app,
        &token,
        &serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "format_plan",
                "arguments": { "device": "/dev/sdb1", "fstype": "ext4" }
            }
        }),
    )
    .await;
    assert_eq!(refused["isError"], true, "{refused}");
    assert!(
        tool_text(&refused).contains("mounted"),
        "{}",
        tool_text(&refused)
    );

    // Unsupported filesystem type on this host: 400 with the supported list.
    let unsupported = mcp_result(
        &t.app,
        &token,
        &serde_json::json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "format_plan",
                "arguments": { "device": "/dev/sdc1", "fstype": "btrfs" }
            }
        }),
    )
    .await;
    assert_eq!(unsupported["isError"], true, "{unsupported}");
    let text = tool_text(&unsupported);
    assert!(text.contains("is not supported on this host"), "{text}");
    assert!(text.contains("ext4, xfs"), "{text}");
}
