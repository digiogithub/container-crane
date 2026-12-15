//! Notification centre (ADR 0016): visibility, read state, channels (delivered to a
//! local mock HTTP server on 127.0.0.1) and producers. No Docker needed.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use axum::routing::{get, post};
use clap::Parser;
use crane_server::config::Config;
use crane_server::notify;
use crane_server::state::AppState;
use crane_store::NotificationLevel;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

struct T {
    router: axum::Router,
    state: AppState,
    admin: String,
    dir: tempfile::TempDir,
}

async fn call(
    router: &axum::Router,
    method: Method,
    path: &str,
    auth: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut b = Request::builder().method(method).uri(path).header("Authorization", format!("Bearer {auth}"));
    let body = match body {
        Some(v) => {
            b = b.header(header::CONTENT_TYPE, "application/json");
            Body::from(v.to_string())
        }
        None => Body::empty(),
    };
    let res = router.clone().oneshot(b.body(body).unwrap()).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn login(router: &axum::Router, user: &str, pw: &str) -> String {
    let req = Request::post("/api/auth")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({"Username": user, "Password": pw}).to_string()))
        .unwrap();
    let res = router.clone().oneshot(req).await.unwrap();
    let v: Value = serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    v["jwt"].as_str().unwrap().to_owned()
}

async fn setup() -> T {
    let dir = tempfile::tempdir().unwrap();
    let pw = dir.path().join("pw");
    std::fs::write(&pw, "admin-password-123").unwrap();
    let data = dir.path().join("data");
    let missing_docker = dir.path().join("no-such-docker");
    let config = Config::parse_from([
        "container-crane",
        "--admin-password-file",
        pw.to_str().unwrap(),
        "--data",
        data.to_str().unwrap(),
        "--docker-bin",
        missing_docker.to_str().unwrap(),
    ]);
    let store = crane_store::Store::in_memory().await.unwrap();
    let secrets = crane_store::crypto::SecretBox::new(&[4u8; 32]).unwrap();
    let state = AppState::from_parts(config, store, secrets).await.unwrap();
    let router = crane_server::api::router(state.clone());
    let admin = login(&router, "admin", "admin-password-123").await;
    T { router, state, admin, dir }
}

impl T {
    async fn env(&self, name: &str, url: &str) -> i64 {
        let (s, env) = call(
            &self.router,
            Method::POST,
            "/api/crane/environments",
            &self.admin,
            Some(json!({"name": name, "kind": "docker", "url": url})),
        )
        .await;
        assert_eq!(s, StatusCode::CREATED, "{env:?}");
        env["id"].as_i64().unwrap()
    }

    /// A standard user with operator access to `envs`; returns its JWT.
    async fn user(&self, name: &str, envs: &[i64]) -> String {
        let (s, u) = call(
            &self.router,
            Method::POST,
            "/api/users",
            &self.admin,
            Some(json!({"Username": name, "Password": "user-password-123", "Role": 2})),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{u:?}");
        for env in envs {
            let (s, _) = call(
                &self.router,
                Method::POST,
                "/api/crane/role-bindings",
                &self.admin,
                Some(json!({"subject": {"kind": "user", "id": u["Id"]}, "scope": {"kind": "environment", "id": env}, "role": "operator"})),
            )
            .await;
            assert_eq!(s, StatusCode::CREATED);
        }
        login(&self.router, name, "user-password-123").await
    }

    async fn notify(&self, level: NotificationLevel, env: Option<i64>, title: &str) -> i64 {
        let mut n = notify::new(level, "test.event", title);
        n.environment_id = env;
        notify::notify(&self.state, n).await.unwrap().id
    }

    async fn titles(&self, jwt: &str, query: &str) -> Vec<String> {
        let (s, v) = call(&self.router, Method::GET, &format!("/api/crane/notifications{query}"), jwt, None).await;
        assert_eq!(s, StatusCode::OK, "{v:?}");
        v.as_array().unwrap().iter().map(|n| n["title"].as_str().unwrap().to_owned()).collect()
    }

    async fn unread(&self, jwt: &str) -> i64 {
        let (s, v) = call(&self.router, Method::GET, "/api/crane/notifications/unread-count", jwt, None).await;
        assert_eq!(s, StatusCode::OK);
        v["unread"].as_i64().unwrap()
    }
}

#[tokio::test]
async fn visibility_follows_environment_access() {
    let t = setup().await;
    let (e1, e2) = (t.env("one", "unix:///nonexistent/a.sock").await, t.env("two", "unix:///nonexistent/b.sock").await);
    t.notify(NotificationLevel::Error, Some(e1), "one is down").await;
    t.notify(NotificationLevel::Info, Some(e2), "two is up").await;
    t.notify(NotificationLevel::Error, None, "backup failed").await;
    let ana = t.user("ana", &[e1]).await;
    let bob = t.user("bob", &[]).await;

    assert_eq!(t.titles(&t.admin, "").await, ["backup failed", "two is up", "one is down"]);
    assert_eq!(t.titles(&ana, "").await, ["one is down"], "own environment only, no environment-less ones");
    assert!(t.titles(&bob, "").await.is_empty());
    assert_eq!((t.unread(&t.admin).await, t.unread(&ana).await, t.unread(&bob).await), (3, 1, 0));

    let (_, list) = call(&t.router, Method::GET, "/api/crane/notifications", &ana, None).await;
    assert_eq!(list[0]["environmentName"], "one");
    assert_eq!(list[0]["level"], "error");
    assert_eq!(list[0]["read"], false);

    // Channels are for administrators.
    assert_eq!(
        call(&t.router, Method::GET, "/api/crane/notification-channels", &ana, None).await.0,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn read_state_unread_count_and_filters() {
    let t = setup().await;
    let a = t.notify(NotificationLevel::Info, None, "a").await;
    let b = t.notify(NotificationLevel::Warning, None, "b").await;
    t.notify(NotificationLevel::Error, None, "c").await;

    assert_eq!(t.titles(&t.admin, "?level=warning").await, ["c", "b"]);
    assert_eq!(t.titles(&t.admin, &format!("?before={b}")).await, ["a"]);
    assert_eq!(t.titles(&t.admin, "?limit=1").await, ["c"]);
    let (s, _) = call(&t.router, Method::GET, "/api/crane/notifications?level=loud", &t.admin, None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    let (s, r) =
        call(&t.router, Method::POST, "/api/crane/notifications/read", &t.admin, Some(json!({"upTo": a}))).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!((r["unread"].as_i64(), r["lastReadId"].as_i64()), (Some(2), Some(a)));
    assert_eq!(t.titles(&t.admin, "?unread=true").await, ["c", "b"]);
    let (_, list) = call(&t.router, Method::GET, "/api/crane/notifications", &t.admin, None).await;
    assert_eq!(
        list.as_array().unwrap().iter().map(|n| n["read"].as_bool().unwrap()).collect::<Vec<_>>(),
        [false, false, true]
    );

    let (_, r) = call(&t.router, Method::POST, "/api/crane/notifications/read", &t.admin, Some(json!({}))).await;
    assert_eq!(r["unread"], 0);
    assert!(t.titles(&t.admin, "?unread=true").await.is_empty());
    t.notify(NotificationLevel::Info, None, "d").await;
    assert_eq!(t.unread(&t.admin).await, 1);
}

type Received = Arc<Mutex<Vec<(String, Value)>>>;

/// A webhook receiver on 127.0.0.1: records `(path, body)`; `/fail/...` answers 500.
async fn mock_receiver() -> (String, Received) {
    let got: Received = Arc::default();
    let rec = got.clone();
    let app = axum::Router::new().route(
        "/{kind}/{token}",
        post(
            move |axum::extract::Path((kind, token)): axum::extract::Path<(String, String)>,
                  body: axum::Json<Value>| {
                let rec = rec.clone();
                async move {
                    rec.lock().unwrap().push((format!("/{kind}/{token}"), body.0));
                    if kind == "fail" { StatusCode::INTERNAL_SERVER_ERROR } else { StatusCode::NO_CONTENT }
                }
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), got)
}

async fn wait_for(got: &Received, n: usize) -> Vec<(String, Value)> {
    for _ in 0..100 {
        if got.lock().unwrap().len() >= n {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let mut v = got.lock().unwrap().clone();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

#[tokio::test]
async fn channels_mask_the_url_and_deliver_each_format() {
    let t = setup().await;
    let (base, got) = mock_receiver().await;
    let mut ids = Vec::new();
    for format in ["generic", "slack", "discord", "google_chat"] {
        let (s, c) = call(
            &t.router,
            Method::POST,
            "/api/crane/notification-channels",
            &t.admin,
            Some(json!({"name": format, "url": format!("{base}/{format}/secret-token-{format}"), "format": format, "minLevel": "warning"})),
        )
        .await;
        assert_eq!(s, StatusCode::CREATED, "{c:?}");
        assert!(!c.to_string().contains("secret-token"), "{c}");
        assert_eq!(c["url"], format!("{}/…", base));
        ids.push(c["id"].as_i64().unwrap());
    }
    let (_, list) = call(&t.router, Method::GET, "/api/crane/notification-channels", &t.admin, None).await;
    assert_eq!(list.as_array().unwrap().len(), 4);
    assert!(!list.to_string().contains("secret-token"));
    // The URL is encrypted at rest.
    for id in &ids {
        let c = t.state.store().notification_channel(*id).await.unwrap();
        let ct = t.state.store().secret(c.url_secret).await.unwrap();
        assert!(!String::from_utf8_lossy(&ct).contains("secret-token"));
        assert!(String::from_utf8(t.state.secrets().decrypt(&ct).unwrap()).unwrap().contains("secret-token"));
    }

    // Invalid input.
    for bad in [
        json!({"name": "x"}),
        json!({"name": "x", "url": "ftp://h/x"}),
        json!({"name": "x", "url": "http://u:p@h/x"}),
        json!({"name": "x", "url": "http://h/x", "format": "teams"}),
    ] {
        let (s, _) = call(&t.router, Method::POST, "/api/crane/notification-channels", &t.admin, Some(bad)).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
    }

    // Below the channels' minimum level: nothing sent.
    t.notify(NotificationLevel::Info, None, "quiet").await;
    // At or above: each channel gets its format.
    let mut n = notify::new(NotificationLevel::Error, "environment.down", "Environment one is down");
    n.message = "connection refused".into();
    notify::notify(&t.state, n).await.unwrap();
    let v = wait_for(&got, 4).await;
    assert_eq!(v.len(), 4, "{v:?}");
    assert_eq!(v[0].0, "/discord/secret-token-discord");
    assert_eq!(v[0].1, json!({"content": "[ERROR] Environment one is down\nconnection refused"}));
    assert_eq!(v[1].0, "/generic/secret-token-generic");
    assert_eq!((v[1].1["kind"].as_str(), v[1].1["level"].as_str()), (Some("environment.down"), Some("error")));
    assert_eq!(v[2].0, "/google_chat/secret-token-google_chat");
    assert_eq!(v[2].1, json!({"text": "*[ERROR] Environment one is down*\nconnection refused"}));
    assert_eq!(v[3].1, json!({"text": "[ERROR] Environment one is down\nconnection refused"}));
    for _ in 0..50 {
        let (_, list) = call(&t.router, Method::GET, "/api/crane/notification-channels", &t.admin, None).await;
        if list.as_array().unwrap().iter().all(|c| c["lastDeliveryOk"] == true) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let (_, list) = call(&t.router, Method::GET, "/api/crane/notification-channels", &t.admin, None).await;
    assert!(
        list.as_array().unwrap().iter().all(|c| c["lastDeliveryOk"] == true && c["lastDeliveryAt"].is_i64()),
        "{list}"
    );

    // Kinds filter, disable, update keeps the URL, test, failure, delete.
    let generic = ids[0];
    let (s, c) = call(
        &t.router,
        Method::PUT,
        &format!("/api/crane/notification-channels/{generic}"),
        &t.admin,
        Some(json!({"kinds": ["stack.deploy_failed"], "enabled": false})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{c:?}");
    assert_eq!(
        (c["kinds"].clone(), c["enabled"].clone(), c["format"].clone()),
        (json!(["stack.deploy_failed"]), json!(false), json!("generic"))
    );
    got.lock().unwrap().clear();
    let (s, r) =
        call(&t.router, Method::POST, &format!("/api/crane/notification-channels/{generic}/test"), &t.admin, None)
            .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(r["ok"], true, "{r}");
    let v = wait_for(&got, 1).await;
    assert_eq!(v[0].0, "/generic/secret-token-generic", "the stored URL was kept");
    assert_eq!(v[0].1["kind"], "test");

    let old_secret = t.state.store().notification_channel(generic).await.unwrap().url_secret;
    let (_, c) = call(
        &t.router,
        Method::PUT,
        &format!("/api/crane/notification-channels/{generic}"),
        &t.admin,
        Some(json!({"url": format!("{base}/fail/other-token")})),
    )
    .await;
    assert_eq!(c["url"], format!("{base}/…"));
    assert!(t.state.store().secret(old_secret).await.is_err(), "the replaced URL secret is deleted");
    let (_, r) =
        call(&t.router, Method::POST, &format!("/api/crane/notification-channels/{generic}/test"), &t.admin, None)
            .await;
    assert_eq!((r["ok"].clone(), r["error"].clone()), (json!(false), json!("HTTP 500")));
    assert_eq!(
        (r["channel"]["lastDeliveryOk"].clone(), r["channel"]["lastError"].clone()),
        (json!(false), json!("HTTP 500"))
    );

    let (s, _) =
        call(&t.router, Method::DELETE, &format!("/api/crane/notification-channels/{generic}"), &t.admin, None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, list) = call(&t.router, Method::GET, "/api/crane/notification-channels", &t.admin, None).await;
    assert_eq!(list.as_array().unwrap().len(), 3);
}

/// A Docker engine on a unix socket whose `/info` fails while `up` is false.
async fn flaky_engine(dir: &std::path::Path, up: Arc<AtomicBool>) -> String {
    let sock = dir.join("docker.sock");
    let app = axum::Router::new()
        .route(
            "/info",
            get(move || {
                let up = up.clone();
                async move {
                    if up.load(Ordering::SeqCst) {
                        (
                            StatusCode::OK,
                            axum::Json(json!({"ServerVersion": "29.0.0", "Swarm": {"LocalNodeState": "inactive"}})),
                        )
                    } else {
                        (StatusCode::INTERNAL_SERVER_ERROR, axum::Json(json!({"message": "daemon is shutting down"})))
                    }
                }
            }),
        )
        .route("/containers/json", get(|| async { axum::Json(json!([])) }))
        .route("/images/json", get(|| async { axum::Json(json!([])) }))
        .route("/volumes", get(|| async { axum::Json(json!({"Volumes": []})) }));
    let listener = tokio::net::UnixListener::bind(&sock).unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("unix://{}", sock.display())
}

#[tokio::test]
async fn environment_transitions_are_notified_once() {
    let t = setup().await;
    let up = Arc::new(AtomicBool::new(true));
    let url = flaky_engine(t.dir.path(), up.clone()).await;
    let env = t.env("prod", &url).await;
    let ops = t.user("ops", &[env]).await;
    let snap = format!("/api/endpoints/{env}/snapshot");
    let kinds =
        |v: &Value| v.as_array().unwrap().iter().map(|n| n["kind"].as_str().unwrap().to_owned()).collect::<Vec<_>>();

    assert_eq!(call(&t.router, Method::POST, &snap, &t.admin, None).await.0, StatusCode::NO_CONTENT);
    up.store(false, Ordering::SeqCst);
    call(&t.router, Method::POST, &snap, &t.admin, None).await;
    call(&t.router, Method::POST, &snap, &t.admin, None).await;
    let (_, list) = call(&t.router, Method::GET, "/api/crane/notifications", &ops, None).await;
    assert_eq!(kinds(&list), ["environment.down"], "{list}");
    assert_eq!(list[0]["title"], "Environment prod is down");
    assert_eq!(list[0]["environmentId"], env);
    assert!(list[0]["message"].as_str().unwrap().contains("500"), "{list}");

    up.store(true, Ordering::SeqCst);
    call(&t.router, Method::POST, &snap, &t.admin, None).await;
    let (_, list) = call(&t.router, Method::GET, "/api/crane/notifications", &ops, None).await;
    assert_eq!(kinds(&list), ["environment.up", "environment.down"]);
    assert_eq!(list[0]["level"], "info");
}

#[tokio::test]
async fn failed_stack_deployment_is_notified() {
    let t = setup().await;
    // The docker CLI is missing (see setup), so the deployment fails in the background.
    let env = t.env("dev", "unix:///nonexistent/docker.sock").await;
    let (s, stack) = call(
        &t.router,
        Method::POST,
        &format!("/api/stacks/create/standalone/string?endpointId={env}"),
        &t.admin,
        Some(json!({"Name": "web", "StackFileContent": "services:\n  web:\n    image: nginx\n"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{stack:?}");
    let mut list = Value::Null;
    for _ in 0..100 {
        list = call(&t.router, Method::GET, "/api/crane/notifications", &t.admin, None).await.1;
        if !list.as_array().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(list[0]["kind"], "stack.deploy_failed", "{list}");
    assert_eq!(list[0]["title"], "Stack web failed to deploy");
    assert_eq!(list[0]["environmentId"], env);
    assert_eq!(list[0]["link"], format!("/stacks/{}", stack["Id"]));
}

/// Calls an MCP tool over `/mcp` as `jwt`; returns the text of its result.
async fn mcp_tool(t: &T, jwt: &str, name: &str, args: Value) -> String {
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}});
    let req = Request::post("/mcp")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .header(header::HOST, "crane.example.com")
        .header(header::AUTHORIZATION, format!("Bearer {jwt}"))
        .body(Body::from(body.to_string()))
        .unwrap();
    let res = t.router.clone().oneshot(req).await.unwrap();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let v = serde_json::from_str::<Value>(&text).unwrap_or_else(|_| {
        text.lines()
            .filter_map(|l| l.strip_prefix("data:"))
            .filter_map(|d| serde_json::from_str::<Value>(d.trim()).ok())
            .find(|m| m.get("id").is_some())
            .unwrap_or(Value::String(text.clone()))
    });
    assert_ne!(v["result"]["isError"], true, "{v}");
    v["result"]["content"][0]["text"].as_str().unwrap_or_default().to_owned()
}

#[tokio::test]
async fn mcp_lists_the_callers_notifications_without_reading_them() {
    let t = setup().await;
    let (e1, e2) = (t.env("one", "unix:///nonexistent/a.sock").await, t.env("two", "unix:///nonexistent/b.sock").await);
    t.notify(NotificationLevel::Error, Some(e1), "one is down").await;
    t.notify(NotificationLevel::Info, Some(e1), "one is up").await;
    t.notify(NotificationLevel::Error, Some(e2), "two is down").await;
    let ana = t.user("ana", &[e1]).await;

    let parse = |s: String| -> Vec<Value> { serde_json::from_str(&s).unwrap() };
    let all = parse(mcp_tool(&t, &ana, "list_notifications", json!({})).await);
    let titles: Vec<&str> = all.iter().map(|n| n["title"].as_str().unwrap()).collect();
    assert_eq!(titles, ["one is up", "one is down"], "only environments the caller can access");
    assert_eq!(all[0]["environment"], "one");
    assert!(all[0]["time"].as_str().is_some_and(|t| t.ends_with('Z')), "{:?}", all[0]);

    let errors = parse(mcp_tool(&t, &ana, "list_notifications", json!({"min_level": "error", "limit": 5})).await);
    assert_eq!(errors.len(), 1);
    assert_eq!(t.unread(&ana).await, 2, "listing through MCP does not mark them read");
    let (s, _) =
        call(&t.router, Method::POST, "/api/crane/notifications/read", &ana, Some(json!({"upTo": i64::MAX}))).await;
    assert_eq!(s, StatusCode::OK);
    assert!(parse(mcp_tool(&t, &ana, "list_notifications", json!({"unread_only": true})).await).is_empty());
}
