//! Router-level tests (no network): system endpoints and the authentication flow.

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use clap::Parser;
use crane_server::config::Config;
use crane_server::state::AppState;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

struct App {
    router: axum::Router,
    state: AppState,
}

async fn app_with(args: &[&str]) -> App {
    let mut argv = vec!["container-crane", "--compat-version", "2.45.0"];
    argv.extend_from_slice(args);
    let config = Config::parse_from(argv);
    let store = crane_store::Store::in_memory().await.unwrap();
    let secrets = crane_store::crypto::SecretBox::new(&[0u8; 32]).unwrap();
    let state = AppState::from_parts(config, store, secrets).await.unwrap();
    App { router: crane_server::api::router(state.clone()), state }
}

async fn app() -> App {
    app_with(&[]).await
}

struct Res {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    body: Value,
}

impl App {
    async fn call(&self, req: Request<Body>) -> Res {
        let res = self.router.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let headers = res.headers().clone();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        Res { status, headers, body: serde_json::from_slice(&bytes).unwrap_or(Value::Null) }
    }

    async fn get(&self, path: &str, auth: Option<(&str, &str)>) -> Res {
        let mut b = Request::get(path);
        if let Some((k, v)) = auth {
            b = b.header(k, v);
        }
        self.call(b.body(Body::empty()).unwrap()).await
    }

    async fn post(&self, path: &str, headers: &[(&str, &str)], body: Value) -> Res {
        let mut b = Request::post(path).header(header::CONTENT_TYPE, "application/json");
        for (k, v) in headers {
            b = b.header(*k, *v);
        }
        self.call(b.body(Body::from(body.to_string())).unwrap()).await
    }

    /// Creates the first admin and logs in; returns the JWT.
    async fn admin_jwt(&self) -> String {
        let token = self.state.setup_token().unwrap().to_owned();
        let r = self
            .post(
                "/api/users/admin/init",
                &[("X-Setup-Token", &token)],
                json!({"Username": "admin", "Password": "a-very-long-password"}),
            )
            .await;
        assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
        let r = self.post("/api/auth", &[], json!({"username": "admin", "password": "a-very-long-password"})).await;
        assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
        r.body["jwt"].as_str().unwrap().to_owned()
    }
}

#[tokio::test]
async fn status_is_compatible() {
    let a = app().await;
    let r = a.get("/api/status", None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.body["Version"], "2.45.0");
    assert_eq!(r.body["InstanceID"], a.state.instance_id());
    let r = a.get("/api/system/version", None).await;
    assert_eq!(r.body["ServerVersion"], "2.45.0");
}

#[tokio::test]
async fn unknown_api_route_is_json_404() {
    let r = app().await.get("/api/nope", None).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert!(r.body["details"].as_str().unwrap().contains("/api/nope"));
}

#[tokio::test]
async fn admin_init_requires_setup_token_and_runs_once() {
    let a = app().await;
    assert_eq!(a.get("/api/users/admin/check", None).await.status, StatusCode::NOT_FOUND);
    let body = json!({"Username": "admin", "Password": "a-very-long-password"});
    assert_eq!(a.post("/api/users/admin/init", &[], body.clone()).await.status, StatusCode::FORBIDDEN);
    assert_eq!(
        a.post("/api/users/admin/init", &[("X-Setup-Token", "wrong")], body.clone()).await.status,
        StatusCode::FORBIDDEN
    );
    a.admin_jwt().await;
    assert_eq!(a.get("/api/users/admin/check", None).await.status, StatusCode::NO_CONTENT);
    let token = a.state.setup_token().unwrap().to_owned();
    assert_eq!(a.post("/api/users/admin/init", &[("X-Setup-Token", &token)], body).await.status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn admin_init_enforces_password_policy() {
    let a = app_with(&["--no-setup-token"]).await;
    let r = a.post("/api/users/admin/init", &[], json!({"Username": "admin", "Password": "short"})).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn closed_setup_window_refuses_init() {
    let a = app_with(&["--no-setup-token", "--setup-window", "0"]).await;
    let r =
        a.post("/api/users/admin/init", &[], json!({"Username": "admin", "Password": "a-very-long-password"})).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn login_me_logout_revokes_token() {
    let a = app().await;
    let jwt = a.admin_jwt().await;
    let bearer = format!("Bearer {jwt}");
    let r = a.get("/api/users/me", Some(("Authorization", &bearer))).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.body, json!({"Id": 1, "Username": "admin", "Role": 1}));
    assert_eq!(a.get("/api/users/me", None).await.status, StatusCode::UNAUTHORIZED);
    let r = a.post("/api/auth/logout", &[("Authorization", &bearer)], json!({})).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert_eq!(a.get("/api/users/me", Some(("Authorization", &bearer))).await.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn login_sets_httponly_cookie_and_cookie_auth_works() {
    let a = app().await;
    a.admin_jwt().await;
    let r = a.post("/api/auth", &[], json!({"Username": "admin", "Password": "a-very-long-password"})).await;
    let cookie = r.headers.get(header::SET_COOKIE).unwrap().to_str().unwrap().to_owned();
    assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"));
    let pair = cookie.split(';').next().unwrap();
    assert_eq!(a.get("/api/users/me", Some(("Cookie", pair))).await.status, StatusCode::OK);
    // Cross-site mutation with the cookie is rejected.
    let r = a.post("/api/auth/logout", &[("Cookie", pair), ("Sec-Fetch-Site", "cross-site")], json!({})).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = a.post("/api/auth/logout", &[("Cookie", pair), ("Sec-Fetch-Site", "same-origin")], json!({})).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn wrong_password_is_rejected_and_logged() {
    let a = app().await;
    a.admin_jwt().await;
    let r = a.post("/api/auth", &[], json!({"Username": "admin", "Password": "nope"})).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    let r = a.post("/api/auth", &[], json!({"Username": "ghost", "Password": "nope"})).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    // 1 successful login from admin_jwt + 2 failures.
    assert_eq!(a.state.store().count_auth_log().await.unwrap(), 3);
}

#[tokio::test]
async fn login_is_rate_limited() {
    let a = app().await;
    a.admin_jwt().await;
    let mut last = StatusCode::OK;
    for _ in 0..12 {
        last = a.post("/api/auth", &[], json!({"Username": "admin", "Password": "nope"})).await.status;
    }
    assert_eq!(last, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn api_key_lifecycle() {
    let a = app().await;
    let jwt = a.admin_jwt().await;
    let bearer = format!("Bearer {jwt}");
    // Wrong password.
    let r = a
        .post("/api/users/1/tokens", &[("Authorization", &bearer)], json!({"description": "ci", "password": "bad"}))
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = a
        .post(
            "/api/users/1/tokens",
            &[("Authorization", &bearer)],
            json!({"description": "ci", "password": "a-very-long-password"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    let raw = r.body["rawAPIKey"].as_str().unwrap().to_owned();
    assert!(raw.starts_with("ccr_"));
    let key_id = r.body["apiKey"]["id"].as_i64().unwrap();

    let r = a.get("/api/users/me", Some(("X-API-Key", &raw))).await;
    assert_eq!(r.status, StatusCode::OK);
    // API keys cannot mint API keys.
    let r = a
        .post(
            "/api/users/1/tokens",
            &[("X-API-Key", &raw)],
            json!({"description": "x", "password": "a-very-long-password"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);

    let r = a.get("/api/users/1/tokens", Some(("Authorization", &bearer))).await;
    assert_eq!(r.body.as_array().unwrap().len(), 1);
    assert!(r.body[0]["lastUsed"].as_i64().unwrap() > 0);

    let del = Request::delete(format!("/api/users/1/tokens/{key_id}"))
        .header("Authorization", &bearer)
        .body(Body::empty())
        .unwrap();
    assert_eq!(a.call(del).await.status, StatusCode::NO_CONTENT);
    assert_eq!(a.get("/api/users/me", Some(("X-API-Key", &raw))).await.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn users_list_and_last_admin_protection() {
    let a = app().await;
    let jwt = a.admin_jwt().await;
    let bearer = format!("Bearer {jwt}");
    let r = a.get("/api/users", Some(("Authorization", &bearer))).await;
    assert_eq!(r.body.as_array().unwrap().len(), 1);
    let del = Request::delete("/api/users/1").header("Authorization", &bearer).body(Body::empty()).unwrap();
    assert_eq!(a.call(del).await.status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn mutations_are_recorded_in_the_activity_log() {
    let a = app().await;
    let jwt = a.admin_jwt().await;
    let bearer = format!("Bearer {jwt}");
    let del = Request::delete("/api/users/1").header("Authorization", &bearer).body(Body::empty()).unwrap();
    assert_eq!(a.call(del).await.status, StatusCode::CONFLICT);
    // The log is written in the background.
    let mut entries = serde_json::Value::Null;
    for _ in 0..50 {
        entries = a.get("/api/crane/activity", Some(("Authorization", &bearer))).await.body;
        if entries.as_array().is_some_and(|e| !e.is_empty()) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let e = &entries[0];
    assert_eq!(
        (e["username"].as_str(), e["action"].as_str(), e["target"].as_str(), e["result"].as_str()),
        (Some("admin"), Some("DELETE"), Some("/api/users/1"), Some("409")),
        "{entries}"
    );
}

#[tokio::test]
async fn logs_filter_and_export_as_csv() {
    let a = app().await;
    let jwt = a.admin_jwt().await;
    let bearer = format!("Bearer {jwt}");
    assert_eq!(a.login("admin", "wrong-password").await.status, StatusCode::UNPROCESSABLE_ENTITY);
    let del = Request::delete("/api/users/1").header("Authorization", &bearer).body(Body::empty()).unwrap();
    a.call(del).await;
    let mut entries = Value::Null;
    for _ in 0..50 {
        entries = a.get("/api/crane/activity?user=admin&search=users", Some(("Authorization", &bearer))).await.body;
        if entries.as_array().is_some_and(|e| !e.is_empty()) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(entries[0]["target"], "/api/users/1");
    let none = a.get("/api/crane/activity?user=nobody", Some(("Authorization", &bearer))).await.body;
    assert_eq!(none, json!([]));

    let fails = a.get("/api/crane/auth-log?search=failure", Some(("Authorization", &bearer))).await;
    assert_eq!(fails.status, StatusCode::OK);
    assert_eq!(fails.body.as_array().unwrap().len(), 1, "{}", fails.body);
    assert_eq!(fails.body[0]["username"], "admin");

    let req = Request::get("/api/crane/activity/export").header("Authorization", &bearer).body(Body::empty()).unwrap();
    let res = a.router.clone().oneshot(req).await.unwrap();
    assert_eq!(res.headers()["content-type"], "text/csv; charset=utf-8");
    let csv = String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    let mut lines = csv.lines();
    assert_eq!(lines.next(), Some("time,user,action,target,environment_id,environment,result"));
    assert!(lines.any(|l| l.ends_with(",admin,DELETE,/api/users/1,,,409")), "{csv}");
    let ok = a.get("/api/crane/auth-log?result=success", Some(("Authorization", &bearer))).await.body;
    assert!(ok.as_array().unwrap().iter().all(|e| e["result"] == "success") && !ok.as_array().unwrap().is_empty());
    let req = Request::get("/api/crane/auth-log/export").header("Authorization", &bearer).body(Body::empty()).unwrap();
    let csv = a.router.clone().oneshot(req).await.unwrap().into_body().collect().await.unwrap().to_bytes();
    assert!(String::from_utf8_lossy(&csv).contains(",admin,"));
}

impl App {
    async fn put(&self, path: &str, bearer: &str, body: Value) -> Res {
        let req = Request::put(path)
            .header(header::CONTENT_TYPE, "application/json")
            .header("Authorization", bearer)
            .body(Body::from(body.to_string()))
            .unwrap();
        self.call(req).await
    }

    async fn login(&self, user: &str, password: &str) -> Res {
        self.post("/api/auth", &[], json!({"username": user, "password": password})).await
    }
}

#[tokio::test]
async fn user_updates_and_password_changes() {
    let a = app().await;
    let admin = format!("Bearer {}", a.admin_jwt().await);
    let r = a
        .post(
            "/api/users",
            &[("Authorization", &admin)],
            json!({"Username": "bob", "Password": "bob-password-long", "Role": 2}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    let bob_id = r.body["Id"].as_i64().unwrap();
    let bob = format!("Bearer {}", a.login("bob", "bob-password-long").await.body["jwt"].as_str().unwrap());

    // Users read themselves, not others; they cannot promote themselves.
    assert_eq!(a.get(&format!("/api/users/{bob_id}"), Some(("Authorization", &bob))).await.body["Username"], "bob");
    assert_eq!(a.get("/api/users/1", Some(("Authorization", &bob))).await.status, StatusCode::FORBIDDEN);
    assert_eq!(a.put(&format!("/api/users/{bob_id}"), &bob, json!({"Role": 1})).await.status, StatusCode::FORBIDDEN);

    // Own password change needs the current one, then revokes the old session.
    let path = format!("/api/users/{bob_id}/passwd");
    let wrong = a.put(&path, &bob, json!({"Password": "nope", "NewPassword": "bob-new-password-1"})).await;
    assert_eq!(wrong.status, StatusCode::FORBIDDEN);
    let short = a.put(&path, &bob, json!({"Password": "bob-password-long", "NewPassword": "x"})).await;
    assert_eq!(short.status, StatusCode::BAD_REQUEST);
    let ok = a.put(&path, &bob, json!({"Password": "bob-password-long", "NewPassword": "bob-new-password-1"})).await;
    assert_eq!(ok.status, StatusCode::NO_CONTENT);
    assert_eq!(a.get("/api/users/me", Some(("Authorization", &bob))).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(a.login("bob", "bob-new-password-1").await.status, StatusCode::OK);

    // Administrators rename, promote and reset passwords without the current one.
    let r = a
        .put(
            &format!("/api/users/{bob_id}"),
            &admin,
            json!({"Username": "robert", "Role": 1, "NewPassword": "reset-password-123"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    assert_eq!((r.body["Username"].as_str(), r.body["Role"].as_i64()), (Some("robert"), Some(1)));
    assert_eq!(a.login("robert", "reset-password-123").await.status, StatusCode::OK);
    // Demoting is fine while another administrator remains; the last one is protected.
    assert_eq!(a.put(&format!("/api/users/{bob_id}"), &admin, json!({"Role": 2})).await.status, StatusCode::OK);
    assert_eq!(a.put("/api/users/1", &admin, json!({"Role": 2})).await.status, StatusCode::CONFLICT);
    // Renaming onto an existing username conflicts.
    assert_eq!(
        a.put(&format!("/api/users/{bob_id}"), &admin, json!({"Username": "admin"})).await.status,
        StatusCode::CONFLICT
    );
}

#[tokio::test]
async fn public_settings_and_system_info() {
    let a = app().await;
    let r = a.get("/api/settings/public", None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.body["AuthenticationMethod"], 1);
    assert!(r.body["RequiredPasswordLength"].as_i64().unwrap() >= 12);
    assert_eq!(a.get("/api/system/info", None).await.status, StatusCode::UNAUTHORIZED);
    let admin = format!("Bearer {}", a.admin_jwt().await);
    let r = a.get("/api/system/info", Some(("Authorization", &admin))).await;
    assert_eq!((r.body["Agents"].as_i64(), r.body["EdgeAgents"].as_i64()), (Some(0), Some(0)));
    assert!(r.body["Platform"].is_string());

    // Nodes across environments: snapshot counts, one for an environment never snapshotted.
    let auth = Some(("Authorization", admin.as_str()));
    assert_eq!(a.get("/api/system/nodes", None).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(a.get("/api/system/nodes", auth).await.body, json!({"nodes": 0}));
    let store = a.state.store();
    let env = |name: &str| crane_store::NewEnvironment {
        id: None,
        name: name.into(),
        kind: crane_core::model::EnvironmentKind::KubernetesLocal,
        url: String::new(),
        public_url: None,
        group_id: 1,
        tag_ids: vec![],
    };
    let k = store.create_environment(env("k")).await.unwrap();
    store.create_environment(env("never")).await.unwrap();
    let snap = crane_store::Snapshot {
        environment_id: k.id,
        status: 1,
        taken_at: 1,
        data: json!({"NodeCount": 3}),
        error: String::new(),
    };
    store.put_snapshot(&snap).await.unwrap();
    assert_eq!(a.get("/api/system/nodes", auth).await.body, json!({"nodes": 4}));

    // Stacks go with their environment, so none is ever orphaned.
    let stack = store
        .create_stack(crane_store::NewStack {
            id: None,
            name: "web".into(),
            stack_type: 3,
            environment_id: k.id,
            entry_point: "k8s-deployment.yml".into(),
            env: vec![],
            namespace: Some("default".into()),
            swarm_id: None,
            created_by: "admin".into(),
        })
        .await
        .unwrap();
    let assoc = |id: i64, q: &str| format!("/api/stacks/{id}/associate?{q}");
    let q = format!("endpointId={}&swarmId=0&orphanedRunning=false", k.id);
    assert_eq!(a.put(&assoc(stack.id, &q), &admin, Value::Null).await.status, StatusCode::BAD_REQUEST);
    assert_eq!(a.put(&assoc(stack.id + 50, &q), &admin, Value::Null).await.status, StatusCode::NOT_FOUND);
    assert_eq!(a.put(&assoc(stack.id, "swarmId=0"), &admin, Value::Null).await.status, StatusCode::BAD_REQUEST);

    let r = a.get("/api/motd", auth).await;
    assert_eq!((r.status, &r.body["Message"], &r.body["Hash"]), (StatusCode::OK, &json!(""), &json!([])));
    assert_eq!(a.get("/api/motd", None).await.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn settings_read_update_and_apply() {
    let a = app().await;
    let admin = format!("Bearer {}", a.admin_jwt().await);
    let r = a.get("/api/settings", Some(("Authorization", &admin))).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.body["EnableTelemetry"], false);
    assert!(r.body["SnapshotInterval"].is_string());

    for bad in [
        json!({"SnapshotInterval": "10s"}),
        json!({"UserSessionTimeout": "1000h"}),
        json!({"UserSessionTimeout": "8 hours"}),
        json!({"LogoURL": "javascript:alert(1)"}),
    ] {
        assert_eq!(a.put("/api/settings", &admin, bad.clone()).await.status, StatusCode::BAD_REQUEST, "{bad}");
    }
    let r = a
        .put(
            "/api/settings",
            &admin,
            json!({"LogoURL": "https://example.com/logo.png", "SnapshotInterval": "10m", "UserSessionTimeout": "1h30m", "EnableTelemetry": true}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(
        (
            r.body["SnapshotInterval"].as_str(),
            r.body["UserSessionTimeout"].as_str(),
            r.body["EnableTelemetry"].as_bool()
        ),
        (Some("10m"), Some("1h30m"), Some(false))
    );
    assert_eq!(a.get("/api/settings/public", None).await.body["LogoURL"], "https://example.com/logo.png");

    // New sessions get the configured lifetime.
    let jwt = a.login("admin", "a-very-long-password").await.body["jwt"].as_str().unwrap().to_owned();
    use base64::Engine as _;
    let claims: Value = serde_json::from_slice(
        &base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(jwt.split('.').nth(1).unwrap()).unwrap(),
    )
    .unwrap();
    assert_eq!(claims["exp"].as_u64().unwrap() - claims["iat"].as_u64().unwrap(), 5400);

    // Administrators only.
    let user = a
        .post(
            "/api/users",
            &[("Authorization", &admin)],
            json!({"Username": "u", "Password": "user-password-123", "Role": 2}),
        )
        .await;
    assert!(user.status.is_success(), "{}", user.body);
    let u = format!("Bearer {}", a.login("u", "user-password-123").await.body["jwt"].as_str().unwrap());
    assert_eq!(a.get("/api/settings", Some(("Authorization", &u))).await.status, StatusCode::FORBIDDEN);
    assert_eq!(a.put("/api/settings", &u, json!({"LogoURL": ""})).await.status, StatusCode::FORBIDDEN);
}

/// The per-address login limit keys on the TCP peer; `X-Forwarded-For` counts only when
/// a trusted proxy sent it, so a client cannot rotate a fake header to dodge the limit.
#[tokio::test]
async fn login_limit_uses_the_peer_unless_a_trusted_proxy_forwards() {
    let a = app_with(&["--trusted-proxies", "10.42.0.0/16"]).await;
    a.admin_jwt().await;
    let attempt = |peer: &str, xff: &str, user: String| {
        let mut req = Request::post("/api/auth")
            .header("content-type", "application/json")
            .header("x-forwarded-for", xff)
            .body(Body::from(json!({"Username": user, "Password": "nope"}).to_string()))
            .unwrap();
        let addr: std::net::SocketAddr = peer.parse().unwrap();
        req.extensions_mut().insert(axum::extract::ConnectInfo(addr));
        a.router.clone().oneshot(req)
    };
    // A direct client rotating fake forwarded addresses (and usernames) is still limited.
    let mut last = StatusCode::OK;
    for i in 0..12 {
        last = attempt("203.0.113.9:4000", &format!("198.51.100.{i}"), format!("u{i}")).await.unwrap().status();
    }
    assert_eq!(last, StatusCode::TOO_MANY_REQUESTS);
    // Through the trusted proxy, another client is a different address.
    let r = attempt("10.42.0.7:5000", "192.0.2.50", "someone".into()).await.unwrap();
    assert_eq!(r.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let filter = crane_store::LogFilter { limit: 100, ..Default::default() };
    let log = a.state.store().auth_log(&filter).await.unwrap();
    assert!(log.iter().any(|e| e.origin == "192.0.2.50"), "{log:?}");
    assert!(log.iter().any(|e| e.origin == "203.0.113.9"));
}
