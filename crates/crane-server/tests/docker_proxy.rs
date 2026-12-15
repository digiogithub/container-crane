//! Docker proxy and environment RBAC against a mock engine on a unix socket.

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use axum::routing::{get, post};
use clap::Parser;
use crane_server::config::Config;
use crane_server::state::AppState;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

async fn mock_engine(dir: &std::path::Path) -> String {
    let sock = dir.join("docker.sock");
    let app = axum::Router::new()
        .route(
            "/v1.45/containers/json",
            get(|headers: axum::http::HeaderMap| async move {
                // Credentials must never reach the engine.
                assert!(headers.get("authorization").is_none());
                assert!(headers.get("x-api-key").is_none());
                axum::Json(json!([{"Id": "abc", "Names": ["/web"]}]))
            }),
        )
        .route("/containers/abc/start", post(|| async { StatusCode::NO_CONTENT }))
        .route("/info", get(|| async { axum::Json(json!({"ServerVersion": "29.0.0", "NCPU": 8, "MemTotal": 1024, "Swarm": {"LocalNodeState": "inactive"}})) }))
        .route(
            "/containers/json",
            get(|| async {
                axum::Json(json!([
                    {"Id": "a", "ImageID": "i2", "State": "running", "Status": "Up 1 hour (healthy)"},
                    {"Id": "b", "State": "exited", "Status": "Exited (0)", "Labels": {"io.portainer.accesscontrol.users": "dev"}}
                ]))
            }),
        )
        .route("/images/json", get(|| async { axum::Json(json!([{"Id": "i1"}, {"Id": "i2"}, {"Id": "i3"}])) }))
        .route("/volumes", get(|| async { axum::Json(json!({"Volumes": [{"Name": "v"}]})) }))
        .route(
            "/volumes/{name}",
            get(|axum::extract::Path(name): axum::extract::Path<String>| async move {
                let labels = if name == "mine" { json!({"io.portainer.accesscontrol.users": "dev"}) } else { json!({}) };
                axum::Json(json!({"Name": name, "Labels": labels}))
            }),
        )
        // The agent's file API.
        .route("/v2/browse/ls", get(|| async { axum::Json(json!([{"Name": "f", "Size": 1, "Dir": false}])) }))
        .route("/containers/create", post(|| async { (StatusCode::CREATED, axum::Json(json!({"Id": "new"}))) }))
        .route(
            "/containers/{id}/json",
            get(|axum::extract::Path(id): axum::extract::Path<String>| async move {
                // Short ids and names resolve to the full id, as the engine does.
                let full = match id.as_str() {
                    "a" | "web-a" => "a",
                    "b" => "b",
                    "new" | "mine" => "new",
                    _ => return (StatusCode::NOT_FOUND, axum::Json(json!({"message": "No such container"}))),
                };
                let labels = if full == "b" { json!({"io.portainer.accesscontrol.users": "dev"}) } else { json!({}) };
                let host = if full == "b" {
                    json!({"DeviceRequests": [{"Driver": "", "Count": 0, "DeviceIDs": ["0", "1"], "Capabilities": [["gpu"]]}]})
                } else {
                    json!({})
                };
                (StatusCode::OK, axum::Json(json!({"Id": full, "Config": {"Labels": labels}, "HostConfig": host})))
            }),
        )
        .route("/containers/{id}", axum::routing::delete(|| async { StatusCode::NO_CONTENT }))
        .route("/containers/{id}/stop", post(|| async { StatusCode::NO_CONTENT }))
        .route("/containers/{id}/rename", post(|| async { StatusCode::NO_CONTENT }))
        .route("/containers/{id}/start", post(|| async { StatusCode::NO_CONTENT }))
        .route(
            "/services/{id}",
            get(|axum::extract::Path(id): axum::extract::Path<String>| async move {
                if id != "svc1" {
                    return (StatusCode::NOT_FOUND, axum::Json(json!({"message": "service not found"})));
                }
                (StatusCode::OK, axum::Json(json!({"ID": "svc1", "Version": {"Index": 7}, "Spec": {"Name": "web", "TaskTemplate": {"ContainerSpec": {"Image": "nginx:1.25@sha256:abc"}}}})))
            }),
        )
        .route(
            "/services/{id}/update",
            post(|axum::extract::RawQuery(q): axum::extract::RawQuery, body: axum::Json<Value>| async move {
                // Echo what the engine received.
                axum::Json(json!({"query": q, "spec": body.0}))
            }),
        )
        .route("/networks", get(|| async { axum::Json(json!([{"Id": "n1", "Name": "bridge"}])) }))
        .route(
            "/v1.45/build",
            post(|headers: axum::http::HeaderMap, body: axum::body::Bytes| async move {
                let config = headers.get("x-registry-config").and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
                axum::Json(json!({"config": config, "len": body.len()}))
            })
            .layer(axum::extract::DefaultBodyLimit::disable()),
        )
        .route(
            "/v1.45/images/create",
            post(|headers: axum::http::HeaderMap| async move {
                // Echo what the engine received so tests can check credential injection.
                let auth = headers.get("x-registry-auth").and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
                axum::Json(json!({"auth": auth}))
            }),
        );
    let listener = tokio::net::UnixListener::bind(&sock).unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("unix://{}", sock.display())
}

struct T {
    router: axum::Router,
    admin: String,
    _dir: tempfile::TempDir,
    url: String,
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
    let url = mock_engine(dir.path()).await;
    let pw = dir.path().join("pw");
    std::fs::write(&pw, "admin-password-123").unwrap();
    let config = Config::parse_from(["container-crane", "--admin-password-file", pw.to_str().unwrap()]);
    let store = crane_store::Store::in_memory().await.unwrap();
    let secrets = crane_store::crypto::SecretBox::new(&[2u8; 32]).unwrap();
    let state = AppState::from_parts(config, store, secrets).await.unwrap();
    let router = crane_server::api::router(state);
    let admin = login(&router, "admin", "admin-password-123").await;
    T { router, admin, _dir: dir, url }
}

#[tokio::test]
async fn admin_creates_environment_and_proxies_docker_calls() {
    let t = setup().await;
    let (s, env) = call(
        &t.router,
        Method::POST,
        "/api/crane/environments",
        &t.admin,
        Some(json!({"name": "local", "kind": "docker", "url": t.url})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{env:?}");
    let id = env["id"].as_i64().unwrap();

    let (s, list) = call(&t.router, Method::GET, "/api/endpoints", &t.admin, None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(list[0]["Type"], 1);
    assert_eq!(list[0]["Name"], "local");

    let (s, containers) = call(
        &t.router,
        Method::GET,
        &format!("/api/endpoints/{id}/docker/v1.45/containers/json?all=1"),
        &t.admin,
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(containers[0]["Id"], "abc");
}

#[tokio::test]
async fn rbac_limits_standard_users() {
    let t = setup().await;
    let (_, env) = call(
        &t.router,
        Method::POST,
        "/api/crane/environments",
        &t.admin,
        Some(json!({"name": "local", "kind": "docker", "url": t.url})),
    )
    .await;
    let env_id = env["id"].as_i64().unwrap();
    let (s, u) = call(
        &t.router,
        Method::POST,
        "/api/users",
        &t.admin,
        Some(json!({"Username": "ops", "Password": "ops-password-123", "Role": 2})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{u:?}");
    let uid = u["Id"].as_i64().unwrap();
    let ops = login(&t.router, "ops", "ops-password-123").await;

    // No binding: environment invisible and proxy forbidden.
    let (_, list) = call(&t.router, Method::GET, "/api/endpoints", &ops, None).await;
    assert_eq!(list.as_array().unwrap().len(), 0);
    let containers = format!("/api/endpoints/{env_id}/docker/v1.45/containers/json");
    assert_eq!(call(&t.router, Method::GET, &containers, &ops, None).await.0, StatusCode::FORBIDDEN);

    // Operator: may read and start, may not create.
    let (s, _) = call(
        &t.router,
        Method::POST,
        "/api/crane/role-bindings",
        &t.admin,
        Some(json!({"subject": {"kind": "user", "id": uid}, "scope": {"kind": "environment", "id": env_id}, "role": "operator"})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    let (_, list) = call(&t.router, Method::GET, "/api/endpoints", &ops, None).await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(call(&t.router, Method::GET, &containers, &ops, None).await.0, StatusCode::OK);
    let start = format!("/api/endpoints/{env_id}/docker/containers/abc/start");
    assert_eq!(call(&t.router, Method::POST, &start, &ops, None).await.0, StatusCode::NO_CONTENT);
    let create = format!("/api/endpoints/{env_id}/docker/containers/create");
    let (s, body) = call(&t.router, Method::POST, &create, &ops, Some(json!({"Image": "nginx"}))).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    assert!(body["details"].as_str().unwrap().contains("resource.create"));

    // Non-admins cannot manage environments or bindings.
    let (s, _) = call(&t.router, Method::GET, "/api/crane/role-bindings", &ops, None).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn path_traversal_and_unreachable_engine() {
    let t = setup().await;
    let (_, env) = call(
        &t.router,
        Method::POST,
        "/api/crane/environments",
        &t.admin,
        Some(json!({"name": "gone", "kind": "docker", "url": "unix:///nonexistent/docker.sock"})),
    )
    .await;
    let id = env["id"].as_i64().unwrap();
    let (s, _) = call(&t.router, Method::GET, &format!("/api/endpoints/{id}/docker/info"), &t.admin, None).await;
    assert_eq!(s, StatusCode::BAD_GATEWAY);
    let (s, _) = call(&t.router, Method::GET, &format!("/api/endpoints/{id}/docker/x/%2e%2e/y"), &t.admin, None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn invalid_environment_urls_are_rejected() {
    let t = setup().await;
    let (s, _) = call(
        &t.router,
        Method::POST,
        "/api/crane/environments",
        &t.admin,
        Some(json!({"name": "bad", "kind": "docker", "url": "ftp://x"})),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
}

/// Against the real local Docker daemon (run explicitly with `--ignored`).
#[tokio::test]
#[ignore = "needs a local Docker daemon at /var/run/docker.sock"]
async fn real_docker_ping() {
    let t = setup().await;
    let (_, env) = call(
        &t.router,
        Method::POST,
        "/api/crane/environments",
        &t.admin,
        Some(json!({"name": "local", "kind": "docker", "url": "unix:///var/run/docker.sock"})),
    )
    .await;
    let id = env["id"].as_i64().unwrap();
    let (s, info) = call(&t.router, Method::GET, &format!("/api/endpoints/{id}/docker/info"), &t.admin, None).await;
    assert_eq!(s, StatusCode::OK);
    assert!(info["ServerVersion"].is_string());
}

async fn mock_kube_api() -> String {
    let app = axum::Router::new()
        .route("/api/v1/namespaces", get(|| async { axum::Json(json!({"kind": "NamespaceList", "items": []})) }))
        .route("/api/v1/namespaces/default/secrets", get(|| async { axum::Json(json!({"kind": "SecretList"})) }))
        .route(
            "/api/v1/pods",
            get(|| async {
                // Streamed, so it goes out chunked like a real API server's list.
                let list = json!({"kind": "PodList", "items": [
                    {"metadata": {"name": "a1", "namespace": "team-a"},
                     "spec": {"containers": [{"name": "web", "image": "registry.example.com/web:1.4.2"}]},
                     "status": {"phase": "Running", "containerStatuses": [
                        {"name": "web", "ready": true, "restartCount": 0, "imageID": "registry.example.com/web@sha256:abc"}]}},
                    {"metadata": {"name": "b1", "namespace": "team-b"}},
                    {"metadata": {"name": "d1", "namespace": "default"}}
                ]})
                .to_string();
                let chunks = vec![Ok::<_, std::io::Error>(list)];
                ([(header::CONTENT_TYPE, "application/json")], Body::from_stream(futures_util::stream::iter(chunks)))
            }),
        )
        .route("/api/v1/namespaces/team-a/pods", get(|| async { axum::Json(json!({"kind": "PodList", "items": []})) }));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    format!(
        "apiVersion: v1\nkind: Config\ncurrent-context: c\nclusters:\n- name: c\n  cluster:\n    server: http://{addr}\n\
         contexts:\n- name: c\n  context:\n    cluster: c\n    user: u\nusers:\n- name: u\n  user:\n    token: t\n"
    )
}

#[tokio::test]
async fn kubernetes_proxy_with_kubeconfig_and_rbac() {
    let t = setup().await;
    let kc = mock_kube_api().await;
    let (s, env) = call(
        &t.router,
        Method::POST,
        "/api/crane/environments",
        &t.admin,
        Some(json!({"name": "k3s", "kind": "kubernetes_kubeconfig", "url": "", "kubeconfig": kc})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{env:?}");
    assert!(env.get("kubeconfig").is_none(), "kubeconfig is write-only");
    assert!(env["url"].as_str().unwrap().starts_with("http://127.0.0.1:"));
    let id = env["id"].as_i64().unwrap();

    let (s, list) = call(&t.router, Method::GET, "/api/endpoints", &t.admin, None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(list[0]["Type"], 5);

    let ns = format!("/api/endpoints/{id}/kubernetes/api/v1/namespaces");
    let (s, body) = call(&t.router, Method::GET, &ns, &t.admin, None).await;
    assert_eq!(s, StatusCode::OK, "{body:?}");
    assert_eq!(body["kind"], "NamespaceList");

    // Read-only user: may list namespaces, may not read secrets.
    let (_, u) = call(
        &t.router,
        Method::POST,
        "/api/users",
        &t.admin,
        Some(json!({"Username": "viewer", "Password": "viewer-password-1", "Role": 2})),
    )
    .await;
    let uid = u["Id"].as_i64().unwrap();
    call(
        &t.router,
        Method::POST,
        "/api/crane/role-bindings",
        &t.admin,
        Some(json!({"subject": {"kind": "user", "id": uid}, "scope": {"kind": "environment", "id": id}, "role": "read_only_user"})),
    )
    .await;
    let viewer = login(&t.router, "viewer", "viewer-password-1").await;
    assert_eq!(call(&t.router, Method::GET, &ns, &viewer, None).await.0, StatusCode::OK);
    let secrets = format!("/api/endpoints/{id}/kubernetes/api/v1/namespaces/default/secrets");
    assert_eq!(call(&t.router, Method::GET, &secrets, &viewer, None).await.0, StatusCode::FORBIDDEN);
    assert_eq!(call(&t.router, Method::GET, &secrets, &t.admin, None).await.0, StatusCode::OK);

    let (s, _) = call(&t.router, Method::DELETE, &format!("/api/crane/environments/{id}"), &t.admin, None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn snapshots_feed_compatible_status() {
    let t = setup().await;
    let (_, up) = call(
        &t.router,
        Method::POST,
        "/api/crane/environments",
        &t.admin,
        Some(json!({"name": "up", "kind": "docker", "url": t.url})),
    )
    .await;
    let (_, down) = call(
        &t.router,
        Method::POST,
        "/api/crane/environments",
        &t.admin,
        Some(json!({"name": "down", "kind": "docker", "url": "unix:///nonexistent.sock"})),
    )
    .await;
    let (s, _) = call(&t.router, Method::POST, "/api/endpoints/snapshot", &t.admin, None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, e) = call(&t.router, Method::GET, &format!("/api/endpoints/{}", up["id"]), &t.admin, None).await;
    assert_eq!(e["Status"], 1);
    let snap = &e["Snapshots"][0];
    assert_eq!(snap["DockerVersion"], "29.0.0");
    assert_eq!(snap["RunningContainerCount"], 1);
    assert_eq!(snap["StoppedContainerCount"], 1);
    assert_eq!(snap["HealthyContainerCount"], 1);
    assert_eq!(snap["ImageCount"], 3);
    assert_eq!(snap["VolumeCount"], 1);
    let (_, e) = call(&t.router, Method::GET, &format!("/api/endpoints/{}", down["id"]), &t.admin, None).await;
    assert_eq!(e["Status"], 2);
    assert_eq!(e["Snapshots"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn kubernetes_namespace_access_for_standard_users() {
    let t = setup().await;
    let kc = mock_kube_api().await;
    let (_, env) = call(
        &t.router,
        Method::POST,
        "/api/crane/environments",
        &t.admin,
        Some(json!({"name": "k", "kind": "kubernetes_kubeconfig", "url": "", "kubeconfig": kc})),
    )
    .await;
    let id = env["id"].as_i64().unwrap();
    let (_, u) = call(
        &t.router,
        Method::POST,
        "/api/users",
        &t.admin,
        Some(json!({"Username": "dev", "Password": "dev-password-123", "Role": 2})),
    )
    .await;
    let uid = u["Id"].as_i64().unwrap();
    call(
        &t.router,
        Method::POST,
        "/api/crane/role-bindings",
        &t.admin,
        Some(json!({"subject": {"kind": "user", "id": uid}, "scope": {"kind": "environment", "id": id}, "role": "standard_user"})),
    )
    .await;
    let dev = login(&t.router, "dev", "dev-password-123").await;
    let k = |p: &str| format!("/api/endpoints/{id}/kubernetes{p}");

    // A filtered list is rebuilt whole: the upstream's chunked framing must not leak
    // into the response, or the server closes the connection without a reply.
    let req =
        Request::get(k("/api/v1/pods")).header("Authorization", format!("Bearer {dev}")).body(Body::empty()).unwrap();
    let res = t.router.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert!(res.headers().get(header::TRANSFER_ENCODING).is_none(), "{:?}", res.headers());

    // Before any grant: only `default`.
    assert_eq!(
        call(&t.router, Method::GET, &k("/api/v1/namespaces/team-a/pods"), &dev, None).await.0,
        StatusCode::FORBIDDEN
    );
    let (s, pods) = call(&t.router, Method::GET, &k("/api/v1/pods"), &dev, None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(pods["items"].as_array().unwrap().len(), 1, "{pods}");

    let access = format!("/api/crane/environments/{id}/namespaces/team-a/access");
    assert_eq!(
        call(&t.router, Method::PUT, &access, &dev, Some(json!({"users": [uid]}))).await.0,
        StatusCode::FORBIDDEN
    );
    let (s, a) = call(&t.router, Method::PUT, &access, &t.admin, Some(json!({"users": [uid], "teams": []}))).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(a["users"], json!([uid]));

    assert_eq!(call(&t.router, Method::GET, &k("/api/v1/namespaces/team-a/pods"), &dev, None).await.0, StatusCode::OK);
    let (_, pods) = call(&t.router, Method::GET, &k("/api/v1/pods"), &dev, None).await;
    let names: Vec<&str> =
        pods["items"].as_array().unwrap().iter().map(|p| p["metadata"]["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["a1", "d1"]);
    // Cluster-scoped writes and other namespaces stay closed; admins are unaffected.
    assert_eq!(
        call(&t.router, Method::GET, &k("/api/v1/persistentvolumes"), &dev, None).await.0,
        StatusCode::FORBIDDEN
    );
    let (_, pods) = call(&t.router, Method::GET, &k("/api/v1/pods"), &t.admin, None).await;
    assert_eq!(pods["items"].as_array().unwrap().len(), 3);

    // Read-only users are namespace-scoped too; helpdesk sees the whole environment.
    for (name, role, visible) in [("ro", "read_only_user", 1), ("hd", "helpdesk", 3)] {
        let (_, u) = call(
            &t.router,
            Method::POST,
            "/api/users",
            &t.admin,
            Some(json!({"Username": name, "Password": "some-password-123", "Role": 2})),
        )
        .await;
        call(
            &t.router,
            Method::POST,
            "/api/crane/role-bindings",
            &t.admin,
            Some(json!({"subject": {"kind": "user", "id": u["Id"]}, "scope": {"kind": "environment", "id": id}, "role": role})),
        )
        .await;
        let jwt = login(&t.router, name, "some-password-123").await;
        let (s, pods) = call(&t.router, Method::GET, &k("/api/v1/pods"), &jwt, None).await;
        assert_eq!(s, StatusCode::OK, "{name}");
        assert_eq!(pods["items"].as_array().unwrap().len(), visible, "{name}: {pods}");
    }
    assert_eq!(
        call(
            &t.router,
            Method::PUT,
            &format!("/api/crane/environments/{id}/namespaces/Bad_NS/access"),
            &t.admin,
            Some(json!({}))
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn teams_and_leader_managed_memberships() {
    let t = setup().await;
    let mut ids = Vec::new();
    for name in ["lead", "member"] {
        let (_, u) = call(
            &t.router,
            Method::POST,
            "/api/users",
            &t.admin,
            Some(json!({"Username": name, "Password": format!("{name}-password-123"), "Role": 2})),
        )
        .await;
        ids.push(u["Id"].as_i64().unwrap());
    }
    let (s, team) =
        call(&t.router, Method::POST, "/api/teams", &t.admin, Some(json!({"Name": "ops", "TeamLeaders": [ids[0]]})))
            .await;
    assert_eq!(s, StatusCode::OK, "{team}");
    let tid = team["Id"].as_i64().unwrap();
    assert_eq!(
        call(&t.router, Method::POST, "/api/teams", &t.admin, Some(json!({"Name": "OPS"}))).await.0,
        StatusCode::CONFLICT
    );

    let lead = login(&t.router, "lead", "lead-password-123").await;
    let member = login(&t.router, "member", "member-password-123").await;
    // Leaders add members but cannot appoint leaders.
    let body = |role: i64| Some(json!({"UserID": ids[1], "TeamID": tid, "Role": role}));
    assert_eq!(call(&t.router, Method::POST, "/api/team_memberships", &lead, body(1)).await.0, StatusCode::FORBIDDEN);
    let (s, m) = call(&t.router, Method::POST, "/api/team_memberships", &lead, body(2)).await;
    assert_eq!(s, StatusCode::OK, "{m}");
    assert_eq!(call(&t.router, Method::POST, "/api/team_memberships", &lead, body(2)).await.0, StatusCode::CONFLICT);
    let (_, ms) = call(&t.router, Method::GET, &format!("/api/teams/{tid}/memberships"), &lead, None).await;
    assert_eq!(ms.as_array().unwrap().len(), 2);
    // Plain members see their team but cannot manage it.
    let (_, teams) = call(&t.router, Method::GET, "/api/teams", &member, None).await;
    assert_eq!(teams[0]["Name"], "ops");
    let mid = m["Id"].as_i64().unwrap();
    assert_eq!(
        call(&t.router, Method::DELETE, &format!("/api/team_memberships/{mid}"), &member, None).await.0,
        StatusCode::FORBIDDEN
    );
    let (s, up) = call(&t.router, Method::PUT, &format!("/api/team_memberships/{mid}"), &t.admin, body(1)).await;
    assert_eq!((s, up["Role"].as_i64()), (StatusCode::OK, Some(1)));
    assert_eq!(
        call(&t.router, Method::DELETE, &format!("/api/team_memberships/{mid}"), &lead, None).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(&t.router, Method::DELETE, &format!("/api/teams/{tid}"), &t.admin, None).await.0,
        StatusCode::NO_CONTENT
    );
    let (_, ms) = call(&t.router, Method::GET, &format!("/api/users/{}/memberships", ids[1]), &member, None).await;
    assert!(ms.as_array().unwrap().is_empty());
}

#[tokio::test]
async fn groups_tags_and_endpoint_updates() {
    let t = setup().await;
    let (_, env) = call(
        &t.router,
        Method::POST,
        "/api/crane/environments",
        &t.admin,
        Some(json!({"name": "d", "kind": "docker", "url": t.url})),
    )
    .await;
    let id = env["id"].as_i64().unwrap();
    let (s, tag) = call(&t.router, Method::POST, "/api/tags", &t.admin, Some(json!({"Name": "prod"}))).await;
    assert_eq!(s, StatusCode::OK, "{tag}");
    let tag_id = tag["ID"].as_i64().unwrap();
    let (s, g) = call(
        &t.router,
        Method::POST,
        "/api/endpoint_groups",
        &t.admin,
        Some(json!({"Name": "edge", "Description": "sites", "TagIDs": [tag_id], "AssociatedEndpoints": [id]})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{g}");
    let gid = g["Id"].as_i64().unwrap();
    let (_, e) = call(&t.router, Method::GET, &format!("/api/endpoints/{id}"), &t.admin, None).await;
    assert_eq!(e["GroupId"], gid);

    // A binding on the group grants access to its environments.
    let (_, u) = call(
        &t.router,
        Method::POST,
        "/api/users",
        &t.admin,
        Some(json!({"Username": "ops", "Password": "ops-password-123", "Role": 2})),
    )
    .await;
    let uid = u["Id"].as_i64().unwrap();
    call(
        &t.router,
        Method::POST,
        "/api/crane/role-bindings",
        &t.admin,
        Some(json!({"subject": {"kind": "user", "id": uid}, "scope": {"kind": "environment_group", "id": gid}, "role": "operator"})),
    )
    .await;
    let ops = login(&t.router, "ops", "ops-password-123").await;
    let (_, list) = call(&t.router, Method::GET, "/api/endpoints", &ops, None).await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(
        call(&t.router, Method::PUT, &format!("/api/endpoints/{id}"), &ops, Some(json!({"Name": "x"}))).await.0,
        StatusCode::FORBIDDEN
    );

    let (s, e) = call(
        &t.router,
        Method::PUT,
        &format!("/api/endpoints/{id}"),
        &t.admin,
        Some(json!({"Name": "renamed", "PublicURL": "docker.example", "TagIDs": [tag_id]})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{e}");
    assert_eq!(
        (e["Name"].as_str(), e["PublicURL"].as_str(), e["TagIds"][0].as_i64()),
        (Some("renamed"), Some("docker.example"), Some(tag_id))
    );
    assert_eq!(
        call(&t.router, Method::PUT, &format!("/api/endpoints/{id}"), &t.admin, Some(json!({"URL": "ftp://x"})))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    let (_, tags) = call(&t.router, Method::GET, "/api/tags", &ops, None).await;
    assert_eq!(tags[0]["Endpoints"][id.to_string()], true);

    // Removing the environment from the group removes the inherited access.
    let (s, _) =
        call(&t.router, Method::DELETE, &format!("/api/endpoint_groups/{gid}/endpoints/{id}"), &t.admin, None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, list) = call(&t.router, Method::GET, "/api/endpoints", &ops, None).await;
    assert!(list.as_array().unwrap().is_empty());
    assert_eq!(
        call(&t.router, Method::DELETE, "/api/endpoint_groups/1", &t.admin, None).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(&t.router, Method::DELETE, &format!("/api/endpoint_groups/{gid}"), &t.admin, None).await.0,
        StatusCode::NO_CONTENT
    );
}

fn decode_auth(v: &Value) -> Value {
    use base64::Engine as _;
    let raw = v["auth"].as_str().unwrap();
    if raw.is_empty() {
        return Value::Null;
    }
    serde_json::from_slice(&base64::engine::general_purpose::URL_SAFE.decode(raw).unwrap()).unwrap()
}

#[tokio::test]
async fn registries_crud_and_pull_credentials() {
    let t = setup().await;
    let (_, env) = call(
        &t.router,
        Method::POST,
        "/api/crane/environments",
        &t.admin,
        Some(json!({"name": "l", "kind": "docker", "url": t.url})),
    )
    .await;
    let id = env["id"].as_i64().unwrap();

    let (s, r) = call(
        &t.router,
        Method::POST,
        "/api/registries",
        &t.admin,
        Some(json!({"Name": "gh", "Type": 8, "Authentication": true, "Username": "me", "Password": "tok"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    assert_eq!((r["URL"].as_str(), r["Authentication"].as_bool()), (Some("ghcr.io"), Some(true)));
    assert!(r.get("Password").is_none());
    let rid = r["Id"].as_i64().unwrap();
    let (s, _) = call(
        &t.router,
        Method::POST,
        "/api/registries",
        &t.admin,
        Some(json!({"Name": "x", "Type": 3, "Authentication": true})),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "custom registry needs URL and password");
    let (s, _) =
        call(&t.router, Method::POST, "/api/registries", &t.admin, Some(json!({"Name": "gh", "Type": 6}))).await;
    assert_eq!(s, StatusCode::CONFLICT);

    // Matching by image host.
    let pull = |q: &str| format!("/api/endpoints/{id}/docker/v1.45/images/create?{q}");
    let (s, echo) = call(&t.router, Method::POST, &pull("fromImage=ghcr.io/org/app&tag=1"), &t.admin, None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(decode_auth(&echo), json!({"username": "me", "password": "tok", "serveraddress": "ghcr.io"}));
    let (_, echo) = call(&t.router, Method::POST, &pull("fromImage=alpine"), &t.admin, None).await;
    assert_eq!(echo["auth"], "");

    // Upstream-style registryId reference.
    use base64::Engine as _;
    let reference = base64::engine::general_purpose::STANDARD.encode(format!(r#"{{"registryId":{rid}}}"#));
    let req = Request::post(pull("fromImage=alpine"))
        .header("Authorization", format!("Bearer {}", t.admin))
        .header("X-Registry-Auth", reference)
        .body(Body::empty())
        .unwrap();
    let res = t.router.clone().oneshot(req).await.unwrap();
    let echo: Value = serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(decode_auth(&echo)["username"], "me");

    // Builds get every stored credential (private base images); the context streams.
    let ctx = vec![7u8; 5 * 1024 * 1024];
    let req = Request::post(format!("/api/endpoints/{id}/docker/v1.45/build?t=app:1"))
        .header("Authorization", format!("Bearer {}", t.admin))
        .header("Content-Type", "application/x-tar")
        .body(Body::from(ctx))
        .unwrap();
    let res = t.router.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let echo: Value = serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(echo["len"], 5 * 1024 * 1024, "large build contexts pass");
    let cfg: Value = serde_json::from_slice(
        &base64::engine::general_purpose::URL_SAFE.decode(echo["config"].as_str().unwrap()).unwrap(),
    )
    .unwrap();
    assert_eq!(cfg["ghcr.io"]["password"], "tok");

    // Update keeps the password when none is given; disabling auth drops it.
    let (s, r) =
        call(&t.router, Method::PUT, &format!("/api/registries/{rid}"), &t.admin, Some(json!({"Username": "other"})))
            .await;
    assert_eq!((s, r["Username"].as_str()), (StatusCode::OK, Some("other")));
    let (_, echo) = call(&t.router, Method::POST, &pull("fromImage=ghcr.io/org/app"), &t.admin, None).await;
    assert_eq!(decode_auth(&echo)["password"], "tok");
    let (_, r) = call(
        &t.router,
        Method::PUT,
        &format!("/api/registries/{rid}"),
        &t.admin,
        Some(json!({"Authentication": false})),
    )
    .await;
    assert_eq!(r["Authentication"], false);
    let (_, echo) = call(&t.router, Method::POST, &pull("fromImage=ghcr.io/org/app"), &t.admin, None).await;
    assert_eq!(echo["auth"], "");

    let (s, list) = call(&t.router, Method::GET, "/api/registries", &t.admin, None).await;
    assert_eq!((s, list.as_array().unwrap().len()), (StatusCode::OK, 1));
    let (s, _) = call(&t.router, Method::DELETE, &format!("/api/registries/{rid}"), &t.admin, None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
}

fn multipart(fields: &[(&str, &str)]) -> (String, String) {
    let boundary = "crane-test-boundary";
    let mut body = String::new();
    for (k, v) in fields {
        body.push_str(&format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n"));
    }
    body.push_str(&format!("--{boundary}--\r\n"));
    (format!("multipart/form-data; boundary={boundary}"), body)
}

async fn post_form(t: &T, fields: &[(&str, &str)]) -> (StatusCode, Value) {
    let (ct, body) = multipart(fields);
    let req = Request::post("/api/endpoints")
        .header("Authorization", format!("Bearer {}", t.admin))
        .header(header::CONTENT_TYPE, ct)
        .body(Body::from(body))
        .unwrap();
    let res = t.router.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

#[tokio::test]
async fn compatible_endpoint_create_and_delete() {
    let t = setup().await;
    let (_, tag) = call(&t.router, Method::POST, "/api/tags", &t.admin, Some(json!({"Name": "prod"}))).await;
    let tag_ids = format!("[{}]", tag["ID"]);
    let (s, e) = post_form(
        &t,
        &[("Name", "docker-a"), ("EndpointCreationType", "1"), ("URL", &t.url), ("TagIds", &tag_ids), ("GroupID", "1")],
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{e}");
    assert_eq!((e["Type"].as_i64(), e["Name"].as_str()), (Some(1), Some("docker-a")));
    assert_eq!(e["TagIds"], json!([tag["ID"]]));
    let id = e["Id"].as_i64().unwrap();
    let (s, info) = call(&t.router, Method::GET, &format!("/api/endpoints/{id}/docker/info"), &t.admin, None).await;
    assert_eq!((s, info["NCPU"].as_i64()), (StatusCode::OK, Some(8)));

    // Bare host:port gets tcp://; invalid TLS material is refused.
    let (s, e) = post_form(&t, &[("Name", "remote"), ("EndpointCreationType", "1"), ("URL", "10.0.0.9:2375")]).await;
    assert_eq!((s, e["URL"].as_str()), (StatusCode::OK, Some("tcp://10.0.0.9:2375")));
    let (s, _) = post_form(
        &t,
        &[
            ("Name", "x"),
            ("EndpointCreationType", "1"),
            ("URL", "10.0.0.9:2376"),
            ("TLS", "true"),
            ("TLSCACertFile", "not a pem"),
        ],
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    for bad in [&[("Name", "x")][..], &[("Name", "x"), ("EndpointCreationType", "3")], &[("EndpointCreationType", "1")]]
    {
        assert_eq!(post_form(&t, bad).await.0, StatusCode::BAD_REQUEST, "{bad:?}");
    }

    let (s, _) = call(&t.router, Method::DELETE, &format!("/api/endpoints/{id}"), &t.admin, None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(
        call(&t.router, Method::GET, &format!("/api/endpoints/{id}"), &t.admin, None).await.0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn compose_stack_from_file_upload() {
    let dir = tempfile::tempdir().unwrap();
    let url = mock_engine(dir.path()).await;
    let pw = dir.path().join("pw");
    std::fs::write(&pw, "admin-password-123").unwrap();
    let config = Config::parse_from([
        "container-crane",
        "--admin-password-file",
        pw.to_str().unwrap(),
        "--data",
        dir.path().join("data").to_str().unwrap(),
        "--docker-bin",
        "/bin/true",
    ]);
    let store = crane_store::Store::in_memory().await.unwrap();
    let state =
        AppState::from_parts(config, store, crane_store::crypto::SecretBox::new(&[2u8; 32]).unwrap()).await.unwrap();
    let router = crane_server::api::router(state);
    let admin = login(&router, "admin", "admin-password-123").await;
    let (_, env) = call(
        &router,
        Method::POST,
        "/api/crane/environments",
        &admin,
        Some(json!({"name": "local", "kind": "docker", "url": url})),
    )
    .await;
    let id = env["id"].as_i64().unwrap();
    let post = |fields: Vec<(&'static str, &'static str)>| {
        let router = router.clone();
        let admin = admin.clone();
        async move {
            let (ct, body) = multipart(&fields);
            let req = Request::post(format!("/api/stacks/create/standalone/file?endpointId={id}"))
                .header("Authorization", format!("Bearer {admin}"))
                .header(header::CONTENT_TYPE, ct)
                .body(Body::from(body))
                .unwrap();
            let res = router.oneshot(req).await.unwrap();
            let status = res.status();
            let bytes = res.into_body().collect().await.unwrap().to_bytes();
            (status, serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null))
        }
    };
    let (s, _) = post(vec![("Name", "web")]).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "file is required");
    let (s, _) = post(vec![("Name", "web"), ("Env", "nope"), ("file", "services: {}")]).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "Env must be JSON");
    let (s, stack) = post(vec![
        ("Name", "web"),
        ("Env", r#"[{"name":"A","value":"1"}]"#),
        ("file", "services:\n  w:\n    image: nginx\n"),
    ])
    .await;
    assert_eq!(s, StatusCode::OK, "{stack}");
    assert_eq!(stack["Env"][0]["value"], "1");
    let (_, f) = call(&router, Method::GET, &format!("/api/stacks/{}/file", stack["Id"]), &admin, None).await;
    assert!(f["StackFileContent"].as_str().unwrap().contains("nginx"));
}

#[tokio::test]
async fn standard_users_only_reach_their_own_resources() {
    let t = setup().await;
    let (_, env) = call(
        &t.router,
        Method::POST,
        "/api/crane/environments",
        &t.admin,
        Some(json!({"name": "local", "kind": "docker", "url": t.url})),
    )
    .await;
    let id = env["id"].as_i64().unwrap();
    let (_, u) = call(
        &t.router,
        Method::POST,
        "/api/users",
        &t.admin,
        Some(json!({"Username": "dev", "Password": "dev-password-123", "Role": 2})),
    )
    .await;
    call(
        &t.router,
        Method::POST,
        "/api/crane/role-bindings",
        &t.admin,
        Some(json!({"subject": {"kind": "user", "id": u["Id"]}, "scope": {"kind": "environment", "id": id}, "role": "standard_user"})),
    )
    .await;
    let dev = login(&t.router, "dev", "dev-password-123").await;
    let d = |p: &str| format!("/api/endpoints/{id}/docker{p}");
    let ids =
        |v: &Value| v.as_array().unwrap().iter().map(|c| c["Id"].as_str().unwrap().to_owned()).collect::<Vec<_>>();

    // Labels grant "b"; "a" belongs to nobody, so only administrators see it.
    let (_, list) = call(&t.router, Method::GET, &d("/containers/json"), &dev, None).await;
    assert_eq!(ids(&list), ["b"]);
    let (_, list) = call(&t.router, Method::GET, &d("/containers/json"), &t.admin, None).await;
    assert_eq!(ids(&list), ["a", "b"]);
    let (s, _) = call(&t.router, Method::POST, &d("/containers/web-a/start"), &dev, None).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "by name too");
    let (s, _) = call(&t.router, Method::GET, &d("/containers/b/json"), &dev, None).await;
    assert_eq!(s, StatusCode::OK);

    // What the user creates is theirs (by any name the engine resolves).
    let (s, c) = call(&t.router, Method::POST, &d("/containers/create"), &dev, Some(json!({"Image": "x"}))).await;
    assert_eq!((s, c["Id"].as_str()), (StatusCode::CREATED, Some("new")));
    let (s, _) = call(&t.router, Method::GET, &d("/containers/mine/json"), &dev, None).await;
    assert_eq!(s, StatusCode::OK);

    // An administrator shares "a" publicly; the owner cannot be overridden by others.
    let (s, rc) = call(
        &t.router,
        Method::POST,
        "/api/resource_controls",
        &t.admin,
        Some(json!({"ResourceID": "a", "Type": 1, "Public": true})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{rc}");
    let (_, list) = call(&t.router, Method::GET, &d("/containers/json"), &dev, None).await;
    assert_eq!(ids(&list), ["a", "b"]);
    let (s, _) = call(
        &t.router,
        Method::PUT,
        &format!("/api/resource_controls/{}", rc["Id"]),
        &dev,
        Some(json!({"AdministratorsOnly": true})),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _) =
        call(&t.router, Method::POST, "/api/resource_controls", &dev, Some(json!({"ResourceID": "z", "Type": 1})))
            .await;
    assert_eq!(s, StatusCode::FORBIDDEN);

    // An owner who makes a resource public keeps the right to change it again.
    let (_, rc) = call(
        &t.router,
        Method::POST,
        "/api/resource_controls",
        &t.admin,
        Some(json!({"ResourceID": "shared", "Type": 1, "Users": [u["Id"]]})),
    )
    .await;
    let rc_path = format!("/api/resource_controls/{}", rc["Id"]);
    let (s, r) = call(&t.router, Method::PUT, &rc_path, &dev, Some(json!({"Public": true, "Users": []}))).await;
    assert_eq!(s, StatusCode::OK, "{r}");
    assert_eq!(r["UserAccesses"][0]["UserId"], u["Id"], "the owner stays listed: {r}");
    let (s, _) = call(&t.router, Method::PUT, &rc_path, &dev, Some(json!({"Public": false, "Users": [u["Id"]]}))).await;
    assert_eq!(s, StatusCode::OK);

    // Deleting a resource removes its control.
    let (s, _) = call(&t.router, Method::DELETE, &d("/containers/mine"), &dev, None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = call(
        &t.router,
        Method::POST,
        "/api/resource_controls",
        &t.admin,
        Some(json!({"ResourceID": "new", "Type": 1, "AdministratorsOnly": true})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "the old control is gone");
}

#[tokio::test]
async fn endpoint_update_sets_access_policies_and_tls() {
    let dir = tempfile::tempdir().unwrap();
    let pw = dir.path().join("pw");
    std::fs::write(&pw, "admin-password-123").unwrap();
    let data = dir.path().join("data");
    let config = Config::parse_from([
        "container-crane",
        "--admin-password-file",
        pw.to_str().unwrap(),
        "--data",
        data.to_str().unwrap(),
    ]);
    let store = crane_store::Store::in_memory().await.unwrap();
    let state =
        AppState::from_parts(config, store, crane_store::crypto::SecretBox::new(&[2u8; 32]).unwrap()).await.unwrap();
    let router = crane_server::api::router(state);
    let admin = login(&router, "admin", "admin-password-123").await;
    let (_, env) = call(
        &router,
        Method::POST,
        "/api/crane/environments",
        &admin,
        Some(json!({"name": "remote", "kind": "docker", "url": "tcp://127.0.0.1:2376"})),
    )
    .await;
    let id = env["id"].as_i64().unwrap();
    let (_, u) = call(
        &router,
        Method::POST,
        "/api/users",
        &admin,
        Some(json!({"Username": "dev", "Password": "dev-password-123", "Role": 2})),
    )
    .await;
    let uid = u["Id"].as_i64().unwrap();
    let dev = login(&router, "dev", "dev-password-123").await;
    let visible = |v: &Value| v.as_array().unwrap().iter().any(|e| e["Id"].as_i64() == Some(id));

    // Access policies replace the environment's user bindings.
    let ep = format!("/api/endpoints/{id}");
    let (s, e) =
        call(&router, Method::PUT, &ep, &admin, Some(json!({"UserAccessPolicies": {uid.to_string(): {"RoleId": 0}}})))
            .await;
    assert_eq!(s, StatusCode::OK, "{e}");
    assert!(visible(&call(&router, Method::GET, "/api/endpoints", &dev, None).await.1));
    let (_, e) = call(&router, Method::GET, &ep, &admin, None).await;
    assert!(e["UserAccessPolicies"][uid.to_string()]["RoleId"].is_i64(), "{e}");
    let (s, _) =
        call(&router, Method::PUT, &ep, &admin, Some(json!({"UserAccessPolicies": {"999": {"RoleId": 0}}}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "unknown user");
    call(&router, Method::PUT, &ep, &admin, Some(json!({"UserAccessPolicies": {}}))).await;
    assert!(!visible(&call(&router, Method::GET, "/api/endpoints", &dev, None).await.1));
    // Group policies too.
    let (s, _) = call(
        &router,
        Method::PUT,
        "/api/endpoint_groups/1",
        &admin,
        Some(json!({"UserAccessPolicies": {uid.to_string(): {"RoleId": 0}}})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert!(visible(&call(&router, Method::GET, "/api/endpoints", &dev, None).await.1));

    // TLS: upload a CA for the environment, then switch TLS on and off.
    let ca = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap().cert.pem();
    let upload = |kind: &str, folder: &str, content: &str| {
        let body = format!(
            "--XB\r\nContent-Disposition: form-data; name=\"file\"; filename=\"f.pem\"\r\n\r\n{content}\r\n--XB--\r\n"
        );
        Request::builder()
            .method(Method::POST)
            .uri(format!("/api/upload/tls/{kind}?folder={folder}"))
            .header(header::AUTHORIZATION, format!("Bearer {admin}"))
            .header(header::CONTENT_TYPE, "multipart/form-data; boundary=XB")
            .body(Body::from(body))
            .unwrap()
    };
    let send = |req: Request<Body>| async { router.clone().oneshot(req).await.unwrap().status() };
    assert_eq!(send(upload("ca", &id.to_string(), &ca)).await, StatusCode::NO_CONTENT);
    assert_eq!(send(upload("other", &id.to_string(), &ca)).await, StatusCode::BAD_REQUEST);
    assert_eq!(send(upload("ca", "../x", &ca)).await, StatusCode::BAD_REQUEST);
    assert_eq!(send(upload("ca", &id.to_string(), "not pem")).await, StatusCode::BAD_REQUEST);
    let tls_of =
        |v: &Value| v.as_array().unwrap().iter().find(|e| e["id"].as_i64() == Some(id)).unwrap()["tls_enabled"].clone();
    let (s, e) = call(&router, Method::PUT, &ep, &admin, Some(json!({"TLS": true, "TLSSkipClientVerify": true}))).await;
    assert_eq!(s, StatusCode::OK, "{e}");
    assert_eq!(tls_of(&call(&router, Method::GET, "/api/crane/environments", &admin, None).await.1), true);
    assert!(!data.join(format!("tls/{id}")).exists(), "uploads are consumed");
    call(&router, Method::PUT, &ep, &admin, Some(json!({"TLS": false}))).await;
    assert_eq!(tls_of(&call(&router, Method::GET, "/api/crane/environments", &admin, None).await.1), false);
}

#[tokio::test]
async fn security_settings_restrict_regular_users() {
    let t = setup().await;
    let (_, env) = call(
        &t.router,
        Method::POST,
        "/api/crane/environments",
        &t.admin,
        Some(json!({"name": "local", "kind": "docker", "url": t.url})),
    )
    .await;
    let id = env["id"].as_i64().unwrap();
    let (_, u) = call(
        &t.router,
        Method::POST,
        "/api/users",
        &t.admin,
        Some(json!({"Username": "dev", "Password": "dev-password-123", "Role": 2})),
    )
    .await;
    call(
        &t.router,
        Method::PUT,
        &format!("/api/endpoints/{id}"),
        &t.admin,
        Some(json!({"UserAccessPolicies": {u["Id"].to_string(): {"RoleId": 0}}})),
    )
    .await;
    let dev = login(&t.router, "dev", "dev-password-123").await;
    let create = format!("/api/endpoints/{id}/docker/v1.45/containers/create");
    let privileged = json!({"Image": "alpine", "HostConfig": {"Privileged": true}});

    let (_, e) = call(&t.router, Method::GET, &format!("/api/endpoints/{id}"), &t.admin, None).await;
    assert_eq!(e["SecuritySettings"]["allowPrivilegedModeForRegularUsers"], true, "{e}");
    let (s, _) = call(&t.router, Method::POST, &create, &dev, Some(privileged.clone())).await;
    assert_ne!(s, StatusCode::FORBIDDEN, "allowed by default");

    let settings = format!("/api/endpoints/{id}/settings");
    let off = json!({"allowPrivilegedModeForRegularUsers": false, "allowBindMountsForRegularUsers": false});
    assert_eq!(call(&t.router, Method::PUT, &settings, &dev, Some(off.clone())).await.0, StatusCode::FORBIDDEN);
    let (s, e) = call(&t.router, Method::PUT, &settings, &t.admin, Some(off)).await;
    assert_eq!(s, StatusCode::OK, "{e}");
    assert_eq!(e["SecuritySettings"]["allowPrivilegedModeForRegularUsers"], false);
    assert_eq!(e["SecuritySettings"]["allowSysctlSettingForRegularUsers"], true, "untouched");

    let (s, _) = call(&t.router, Method::POST, &create, &dev, Some(privileged.clone())).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let bind = json!({"Image": "alpine", "HostConfig": {"Binds": ["/:/host"]}});
    assert_eq!(call(&t.router, Method::POST, &create, &dev, Some(bind)).await.0, StatusCode::FORBIDDEN);
    let (s, _) = call(&t.router, Method::POST, &create, &t.admin, Some(privileged)).await;
    assert_ne!(s, StatusCode::FORBIDDEN, "administrators are not restricted");
    let stack = json!({"Name": "app", "StackFileContent": "services:\n  a:\n    image: x\n    privileged: true\n"});
    let (s, _) = call(
        &t.router,
        Method::POST,
        &format!("/api/stacks/create/standalone/string?endpointId={id}"),
        &dev,
        Some(stack),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "compose files are checked too");

    // The agent's file API: the host filesystem needs managers with host management on,
    // volumes need the volume browser setting (and ownership) for regular users.
    let ls = |q: &str| format!("/api/endpoints/{id}/docker/v2/browse/ls?path=/&{q}");
    assert_eq!(call(&t.router, Method::GET, &ls(""), &dev, None).await.0, StatusCode::FORBIDDEN);
    assert_eq!(
        call(&t.router, Method::GET, &ls(""), &t.admin, None).await.0,
        StatusCode::FORBIDDEN,
        "host management off"
    );
    let (s, v) = call(&t.router, Method::GET, &ls("volumeID=data"), &t.admin, None).await;
    assert_eq!((s, &v[0]["Name"]), (StatusCode::OK, &json!("f")), "{v}");
    // Volume browser on by default for regular users, within ownership.
    assert_eq!(call(&t.router, Method::GET, &ls("volumeID=mine"), &dev, None).await.0, StatusCode::OK);
    assert_eq!(
        call(&t.router, Method::GET, &ls("volumeID=other"), &dev, None).await.0,
        StatusCode::FORBIDDEN,
        "not dev's"
    );
    let change = json!({"allowVolumeBrowserForRegularUsers": false, "enableHostManagementFeatures": true});
    assert_eq!(call(&t.router, Method::PUT, &settings, &t.admin, Some(change)).await.0, StatusCode::OK);
    assert_eq!(call(&t.router, Method::GET, &ls("volumeID=mine"), &dev, None).await.0, StatusCode::FORBIDDEN);
    assert_eq!(call(&t.router, Method::GET, &ls("volumeID=mine"), &t.admin, None).await.0, StatusCode::OK);
    assert_eq!(call(&t.router, Method::GET, &ls(""), &dev, None).await.0, StatusCode::FORBIDDEN, "host stays closed");
    assert_eq!(call(&t.router, Method::GET, &ls(""), &t.admin, None).await.0, StatusCode::OK);
    let versioned = format!("/api/endpoints/{id}/docker/v1.45/browse/ls?path=/");
    assert_eq!(call(&t.router, Method::GET, &versioned, &dev, None).await.0, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn docker_dashboard_and_recreate() {
    let t = setup().await;
    let (_, env) = call(
        &t.router,
        Method::POST,
        "/api/crane/environments",
        &t.admin,
        Some(json!({"name": "local", "kind": "docker", "url": t.url})),
    )
    .await;
    let id = env["id"].as_i64().unwrap();
    let (s, d) = call(&t.router, Method::GET, &format!("/api/docker/{id}/dashboard"), &t.admin, None).await;
    assert_eq!(s, StatusCode::OK, "{d}");
    assert_eq!(
        d,
        json!({
            "containers": {"total": 2, "running": 1, "stopped": 1, "healthy": 1, "unhealthy": 0},
            "images": {"total": 3, "size": 0},
            "volumes": 1, "networks": 1, "services": 0, "stacks": 0
        })
    );
    let (s, imgs) =
        call(&t.router, Method::GET, &format!("/api/docker/{id}/images?withUsage=true"), &t.admin, None).await;
    assert_eq!(s, StatusCode::OK, "{imgs}");
    let used: Vec<bool> = imgs.as_array().unwrap().iter().map(|i| i["Used"].as_bool().unwrap()).collect();
    assert_eq!(used, [false, true, false]);
    let (_, u) = call(
        &t.router,
        Method::POST,
        "/api/users",
        &t.admin,
        Some(json!({"Username": "dev", "Password": "dev-password-123", "Role": 2})),
    )
    .await;
    let dev = login(&t.router, "dev", "dev-password-123").await;
    let dash = format!("/api/docker/{id}/dashboard");
    assert_eq!(call(&t.router, Method::GET, &dash, &dev, None).await.0, StatusCode::FORBIDDEN);
    call(
        &t.router,
        Method::PUT,
        &format!("/api/endpoints/{id}"),
        &t.admin,
        Some(json!({"UserAccessPolicies": {u["Id"].to_string(): {"RoleId": 0}}})),
    )
    .await;
    let (_, d) = call(&t.router, Method::GET, &dash, &dev, None).await;
    assert_eq!((d["containers"]["total"].as_i64(), d["volumes"].as_i64()), (Some(1), Some(0)), "{d}");

    let (s, c) =
        call(&t.router, Method::POST, &format!("/api/docker/{id}/containers/a/recreate"), &t.admin, Some(json!({})))
            .await;
    assert_eq!((s, c["Id"].as_str()), (StatusCode::OK, Some("new")), "{c}");
    let (s, _) =
        call(&t.router, Method::POST, &format!("/api/docker/{id}/containers/a/recreate"), &dev, Some(json!({}))).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "not dev's container");
    let (s, _) =
        call(&t.router, Method::POST, &format!("/api/docker/{id}/containers/zzz/recreate"), &t.admin, None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    // GPU requests of a container.
    let gpus = |c: &str| format!("/api/docker/{id}/containers/{c}/gpus");
    assert_eq!(call(&t.router, Method::GET, &gpus("b"), &t.admin, None).await.1, json!({"gpus": "0,1"}));
    assert_eq!(call(&t.router, Method::GET, &gpus("a"), &t.admin, None).await.1, json!({"gpus": ""}));
    assert_eq!(call(&t.router, Method::GET, &gpus("zzz"), &t.admin, None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(call(&t.router, Method::GET, &gpus("b"), &dev, None).await.1, json!({"gpus": "0,1"}), "dev's container");
    assert_eq!(call(&t.router, Method::GET, &gpus("a"), &dev, None).await.0, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn service_webhooks_and_force_update() {
    let t = setup().await;
    let (_, env) = call(
        &t.router,
        Method::POST,
        "/api/crane/environments",
        &t.admin,
        Some(json!({"name": "local", "kind": "docker", "url": t.url})),
    )
    .await;
    let id = env["id"].as_i64().unwrap();
    let (s, r) = call(
        &t.router,
        Method::PUT,
        &format!("/api/endpoints/{id}/forceupdateservice"),
        &t.admin,
        Some(json!({"serviceID": "svc1", "pullImage": true})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    assert_eq!(r["query"], "version=7");
    assert_eq!(r["spec"]["TaskTemplate"]["ForceUpdate"], 1);
    assert_eq!(r["spec"]["TaskTemplate"]["ContainerSpec"]["Image"], "nginx:1.25", "digest dropped to pull again");

    let (s, w) = call(
        &t.router,
        Method::POST,
        "/api/webhooks",
        &t.admin,
        Some(json!({"ResourceID": "svc1", "EndpointID": id, "WebhookType": 1})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{w}");
    let token = w["Token"].as_str().unwrap().to_owned();
    let dup = json!({"ResourceID": "svc1", "EndpointID": id, "WebhookType": 1});
    assert_eq!(call(&t.router, Method::POST, "/api/webhooks", &t.admin, Some(dup)).await.0, StatusCode::CONFLICT);
    let filters = format!("/api/webhooks?filters=%7B%22ResourceID%22%3A%22svc1%22%2C%22EndpointID%22%3A{id}%7D");
    let (_, list) = call(&t.router, Method::GET, &filters, &t.admin, None).await;
    assert_eq!(list.as_array().map(Vec::len), Some(1), "{list}");

    // The token alone triggers it, with an optional new tag.
    let req = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/webhooks/{token}?tag=1.27"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(t.router.clone().oneshot(req).await.unwrap().status(), StatusCode::NO_CONTENT);
    for bad in
        [format!("/api/webhooks/{token}?tag=a/b"), "/api/webhooks/00000000-0000-0000-0000-000000000000".to_owned()]
    {
        let req = Request::builder().method(Method::POST).uri(bad.clone()).body(Body::empty()).unwrap();
        assert_ne!(t.router.clone().oneshot(req).await.unwrap().status(), StatusCode::NO_CONTENT, "{bad}");
    }
    let wid = w["Id"].as_i64().unwrap();
    let (s, w2) =
        call(&t.router, Method::PUT, &format!("/api/webhooks/{wid}"), &t.admin, Some(json!({"RegistryID": 99}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{w2}");
    let (s, _) = call(&t.router, Method::DELETE, &format!("/api/webhooks/{wid}"), &t.admin, None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
}

/// One MCP JSON-RPC call over `/mcp`; returns (status, result-or-error JSON).
async fn mcp(t: &T, headers: &[(&str, &str)], method: &str, params: Value) -> (StatusCode, Value) {
    let mut req = Request::post("/mcp")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .header(header::HOST, "crane.example.com");
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    let res = t.router.clone().oneshot(req.body(Body::from(body.to_string())).unwrap()).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8_lossy(&bytes);
    // JSON, or an SSE stream whose data lines carry the message.
    let v = serde_json::from_str::<Value>(&text).unwrap_or_else(|_| {
        text.lines()
            .filter_map(|l| l.strip_prefix("data:"))
            .filter_map(|d| serde_json::from_str::<Value>(d.trim()).ok())
            .find(|m| m.get("id").is_some())
            .unwrap_or(Value::String(text.into_owned()))
    });
    (status, v)
}

#[tokio::test]
async fn mcp_tools_act_as_the_caller() {
    let t = setup().await;
    let (_, env) = call(
        &t.router,
        Method::POST,
        "/api/crane/environments",
        &t.admin,
        Some(json!({"name": "local", "kind": "docker", "url": t.url})),
    )
    .await;
    let id = env["id"].as_i64().unwrap();
    let bearer = format!("Bearer {}", t.admin);
    let auth = [("authorization", bearer.as_str())];

    // No header credential: 401 (the UI cookie does not count).
    let (s, _) = mcp(&t, &[], "tools/list", json!({})).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    // A wrong key fails at connection time, not on the first tool call.
    let init0 =
        json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}});
    for bad in [("x-api-key", "ccr_made-up-key"), ("authorization", "Bearer not-a-token")] {
        assert_eq!(mcp(&t, &[bad], "initialize", init0.clone()).await.0, StatusCode::UNAUTHORIZED, "{bad:?}");
    }
    let cookie = format!("crane_session={}", t.admin);
    assert_eq!(mcp(&t, &[("cookie", cookie.as_str())], "tools/list", json!({})).await.0, StatusCode::UNAUTHORIZED);

    let init =
        json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}});
    let (s, r) = mcp(&t, &auth, "initialize", init).await;
    assert_eq!(s, StatusCode::OK, "{r}");
    assert_eq!(r["result"]["serverInfo"]["name"], "container-crane", "{r}");

    // Management tools are off until granted (ADR 0014), even for administrators.
    let tool_names = |r: &Value| -> Vec<String> {
        r["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str().map(str::to_owned)).collect()
    };
    let (_, r) = mcp(&t, &auth, "tools/list", json!({})).await;
    let names = tool_names(&r);
    assert!(names.iter().any(|n| n == "container_logs") && !names.iter().any(|n| n == "container_action"), "{names:?}");
    let start =
        json!({"name": "container_action", "arguments": {"environment_id": id, "container": "abc", "action": "start"}});
    let (_, r) = mcp(&t, &auth, "tools/call", start.clone()).await;
    assert_eq!(r["result"]["isError"], true, "{r}");
    let (s, _) =
        call(&t.router, Method::PUT, "/api/crane/mcp/write-grants/role/1", &t.admin, Some(json!({"enabled": true})))
            .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, r) = mcp(&t, &auth, "tools/list", json!({})).await;
    assert!(tool_names(&r).iter().any(|n| n == "container_action"));

    let (_, r) = mcp(&t, &auth, "tools/call", json!({"name": "list_environments", "arguments": {}})).await;
    let text = r["result"]["content"][0]["text"].as_str().unwrap_or_default();
    assert!(text.contains("\"local\"") && text.contains("\"docker\""), "{r}");
    let (_, r) =
        mcp(&t, &auth, "tools/call", json!({"name": "list_containers", "arguments": {"environment_id": id}})).await;
    let text = r["result"]["content"][0]["text"].as_str().unwrap_or_default();
    let list: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    assert_eq!(list.as_array().map(Vec::len), Some(2), "{r}");
    let (_, r) = mcp(
        &t,
        &auth,
        "tools/call",
        json!({"name": "container_action", "arguments": {"environment_id": id, "container": "abc", "action": "start"}}),
    )
    .await;
    assert_eq!(r["result"]["isError"], false, "{r}");
    let (_, r) = mcp(
        &t,
        &auth,
        "tools/call",
        json!({"name": "inspect_container", "arguments": {"environment_id": id, "container": "../x"}}),
    )
    .await;
    assert_eq!(r["result"]["isError"], true, "{r}");

    // A user without access to the environment gets the API's refusal.
    call(
        &t.router,
        Method::POST,
        "/api/users",
        &t.admin,
        Some(json!({"Username": "dev", "Password": "dev-password-123", "Role": 2})),
    )
    .await;
    let dev_jwt = login(&t.router, "dev", "dev-password-123").await;
    let dev = format!("Bearer {dev_jwt}");
    let (_, r) = mcp(
        &t,
        &[("authorization", dev.as_str())],
        "tools/call",
        json!({"name": "list_containers", "arguments": {"environment_id": id}}),
    )
    .await;
    assert_eq!(r["result"]["isError"], true, "{r}");
    assert!(r["result"]["content"][0]["text"].as_str().unwrap_or_default().starts_with("403"), "{r}");

    // Grants per user or team; RBAC still applies on top of a grant.
    let (_, users) = call(&t.router, Method::GET, "/api/users", &t.admin, None).await;
    let dev_id = users.as_array().unwrap().iter().find(|u| u["Username"] == "dev").unwrap()["Id"].as_i64().unwrap();
    let (_, team) = call(&t.router, Method::POST, "/api/teams", &t.admin, Some(json!({"Name": "ops"}))).await;
    let team_id = team["Id"].as_i64().unwrap();
    let dev_auth = [("authorization", dev.as_str())];
    let (_, r) = mcp(&t, &dev_auth, "tools/list", json!({})).await;
    assert!(!tool_names(&r).iter().any(|n| n == "container_action"), "standard role not granted");
    let (s, _) = call(
        &t.router,
        Method::PUT,
        &format!("/api/crane/mcp/write-grants/team/{team_id}"),
        &dev_jwt,
        Some(json!({"enabled": true})),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "only administrators grant");
    call(
        &t.router,
        Method::PUT,
        &format!("/api/crane/mcp/write-grants/team/{team_id}"),
        &t.admin,
        Some(json!({"enabled": true})),
    )
    .await;
    call(
        &t.router,
        Method::POST,
        "/api/team_memberships",
        &t.admin,
        Some(json!({"UserID": dev_id, "TeamID": team_id, "Role": 2})),
    )
    .await;
    let (_, acc) =
        call(&t.router, Method::GET, &format!("/api/crane/mcp/write-access?user_id={dev_id}"), &t.admin, None).await;
    assert_eq!(
        (acc["allowed"].as_bool(), acc["sources"][0].as_str()),
        (Some(true), Some(format!("team:{team_id}").as_str())),
        "{acc}"
    );
    let (_, r) = mcp(&t, &dev_auth, "tools/list", json!({})).await;
    assert!(tool_names(&r).iter().any(|n| n == "container_action"));
    let (_, r) = mcp(&t, &dev_auth, "tools/call", start.clone()).await;
    assert!(r["result"]["content"][0]["text"].as_str().unwrap_or_default().starts_with("403"), "{r}");
    call(
        &t.router,
        Method::PUT,
        &format!("/api/crane/mcp/write-grants/team/{team_id}"),
        &t.admin,
        Some(json!({"enabled": false})),
    )
    .await;
    call(
        &t.router,
        Method::PUT,
        &format!("/api/crane/mcp/write-grants/user/{dev_id}"),
        &t.admin,
        Some(json!({"enabled": true})),
    )
    .await;
    let (_, acc) = call(&t.router, Method::GET, "/api/crane/mcp/write-access", &dev_jwt, None).await;
    assert_eq!(acc["sources"], json!(["user"]), "{acc}");
    let (s, _) = call(&t.router, Method::GET, "/api/crane/mcp/write-access?user_id=1", &dev_jwt, None).await;
    assert_eq!(s, StatusCode::FORBIDDEN);

    // The global switch caps every grant; administrators can also turn the endpoint off.
    call(&t.router, Method::PUT, "/api/settings", &t.admin, Some(json!({"McpWriteTools": false}))).await;
    let (_, r) = mcp(&t, &auth, "tools/list", json!({})).await;
    let names = tool_names(&r);
    assert!(names.iter().any(|n| n == "container_logs") && !names.iter().any(|n| n == "container_action"), "{names:?}");
    let (_, r) = mcp(
        &t,
        &auth,
        "tools/call",
        json!({"name": "container_action", "arguments": {"environment_id": id, "container": "abc", "action": "start"}}),
    )
    .await;
    assert_eq!(r["result"]["isError"], true, "{r}");
    call(&t.router, Method::PUT, "/api/settings", &t.admin, Some(json!({"McpEnabled": false}))).await;
    assert_eq!(mcp(&t, &auth, "tools/list", json!({})).await.0, StatusCode::NOT_FOUND);

    // Tool writes are in the activity log, marked as coming through MCP.
    let (_, log) = call(&t.router, Method::GET, "/api/crane/activity", &t.admin, None).await;
    assert!(log.as_array().unwrap().iter().any(|e| e["action"] == "POST (mcp)"), "{log}");
}

#[tokio::test]
async fn roles_batch_delete_and_stack_by_name() {
    let t = setup().await;
    let (s, roles) = call(&t.router, Method::GET, "/api/roles", &t.admin, None).await;
    assert_eq!(s, StatusCode::OK);
    let std = roles.as_array().unwrap().iter().find(|r| r["Name"] == "Standard user").unwrap();
    assert_eq!(std["Id"], 3);
    assert_eq!(std["Authorizations"]["stack.deploy"], true, "{std}");

    let mut ids = vec![];
    for n in ["a", "b", "c"] {
        let (_, e) = call(
            &t.router,
            Method::POST,
            "/api/crane/environments",
            &t.admin,
            Some(json!({"name": n, "kind": "docker", "url": t.url})),
        )
        .await;
        ids.push(e["id"].as_i64().unwrap());
    }
    let (s, _) = call(
        &t.router,
        Method::POST,
        "/api/endpoints/delete",
        &t.admin,
        Some(json!({"endpoints": [{"id": ids[0]}, {"id": ids[1], "deleteCluster": false}]})),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) =
        call(&t.router, Method::DELETE, "/api/endpoints", &t.admin, Some(json!({"Endpoints": [{"Id": ids[2]}]}))).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, list) = call(&t.router, Method::GET, "/api/endpoints", &t.admin, None).await;
    assert_eq!(list.as_array().map(Vec::len), Some(0), "{list}");

    let (s, _) = call(&t.router, Method::DELETE, "/api/stacks/name/web", &t.admin, None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "endpointId is required");
    let (s, _) = call(&t.router, Method::DELETE, "/api/stacks/name/web?endpointId=1", &t.admin, None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn registry_access_per_environment() {
    let t = setup().await;
    let (_, env) = call(
        &t.router,
        Method::POST,
        "/api/crane/environments",
        &t.admin,
        Some(json!({"name": "l", "kind": "docker", "url": t.url})),
    )
    .await;
    let id = env["id"].as_i64().unwrap();
    let (_, r) = call(
        &t.router,
        Method::POST,
        "/api/registries",
        &t.admin,
        Some(json!({"Name": "gh", "Type": 8, "Authentication": true, "Username": "me", "Password": "tok"})),
    )
    .await;
    let rid = r["Id"].as_i64().unwrap();
    let (_, u) = call(
        &t.router,
        Method::POST,
        "/api/users",
        &t.admin,
        Some(json!({"Username": "dev", "Password": "dev-password-123", "Role": 2})),
    )
    .await;
    let uid = u["Id"].as_i64().unwrap();
    call(
        &t.router,
        Method::PUT,
        &format!("/api/endpoints/{id}"),
        &t.admin,
        Some(json!({"UserAccessPolicies": {uid.to_string(): {"RoleId": 0}}})),
    )
    .await;
    let dev = login(&t.router, "dev", "dev-password-123").await;
    let pull = format!("/api/endpoints/{id}/docker/v1.45/images/create?fromImage=ghcr.io/org/app");
    let regs = format!("/api/endpoints/{id}/registries");

    // Unrestricted by default.
    let (_, echo) = call(&t.router, Method::POST, &pull, &dev, None).await;
    assert_eq!(decode_auth(&echo)["username"], "me");
    assert_eq!(call(&t.router, Method::GET, &regs, &dev, None).await.1.as_array().map(Vec::len), Some(1));

    // Granted to another user only: dev loses the credentials, the admin keeps them.
    let access = format!("/api/endpoints/{id}/registries/{rid}");
    let (s, _) =
        call(&t.router, Method::PUT, &access, &dev, Some(json!({"UserAccessPolicies": {"1": {"RoleId": 0}}}))).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _) =
        call(&t.router, Method::PUT, &access, &t.admin, Some(json!({"UserAccessPolicies": {"1": {"RoleId": 0}}})))
            .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, echo) = call(&t.router, Method::POST, &pull, &dev, None).await;
    assert_eq!(echo["auth"], "", "{echo}");
    assert_eq!(call(&t.router, Method::GET, &regs, &dev, None).await.1.as_array().map(Vec::len), Some(0));
    let (_, echo) = call(&t.router, Method::POST, &pull, &t.admin, None).await;
    assert_eq!(decode_auth(&echo)["username"], "me");
    use base64::Engine as _;
    let reference = base64::engine::general_purpose::STANDARD.encode(format!(r#"{{"registryId":{rid}}}"#));
    let req = Request::post(&pull)
        .header("Authorization", format!("Bearer {dev}"))
        .header("X-Registry-Auth", reference)
        .body(Body::empty())
        .unwrap();
    assert_eq!(t.router.clone().oneshot(req).await.unwrap().status(), StatusCode::FORBIDDEN);
    let (_, list) = call(&t.router, Method::GET, "/api/registries", &t.admin, None).await;
    assert_eq!(list[0]["RegistryAccesses"][id.to_string()]["UserAccessPolicies"]["1"]["RoleId"], 0, "{list}");

    // Granting dev restores them; empty policies mean administrators only;
    // `Unrestricted` lifts the restriction.
    call(
        &t.router,
        Method::PUT,
        &access,
        &t.admin,
        Some(json!({"UserAccessPolicies": {uid.to_string(): {"RoleId": 0}}})),
    )
    .await;
    assert_eq!(decode_auth(&call(&t.router, Method::POST, &pull, &dev, None).await.1)["username"], "me");
    call(&t.router, Method::PUT, &access, &t.admin, Some(json!({}))).await;
    assert_eq!(call(&t.router, Method::POST, &pull, &dev, None).await.1["auth"], "");
    call(&t.router, Method::PUT, &access, &t.admin, Some(json!({"Unrestricted": true}))).await;
    assert_eq!(decode_auth(&call(&t.router, Method::POST, &pull, &dev, None).await.1)["username"], "me");
    let (_, list) = call(&t.router, Method::GET, "/api/registries", &t.admin, None).await;
    assert_eq!(list[0]["RegistryAccesses"], json!({}));
}

/// A registry API that hands out tokens for `me:pw` (Bearer challenge).
async fn fake_registry() -> String {
    use axum::http::{HeaderMap, StatusCode as S};
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    let realm = format!("Bearer realm=\"{base}/token\",service=\"reg\"");
    let app = axum::Router::new()
        .route(
            "/v2/",
            axum::routing::get(move |h: HeaderMap| {
                let realm = realm.clone();
                async move {
                    if h.get("authorization").is_some_and(|v| v == "Bearer good-token") {
                        (S::OK, [("www-authenticate", String::new())])
                    } else {
                        (S::UNAUTHORIZED, [("www-authenticate", realm)])
                    }
                }
            }),
        )
        .route(
            "/token",
            axum::routing::get(|h: HeaderMap| async move {
                // base64("me:pw")
                if h.get("authorization").is_some_and(|v| v == "Basic bWU6cHc=") {
                    (S::OK, axum::Json(json!({"token": "good-token"})))
                } else {
                    (S::UNAUTHORIZED, axum::Json(json!({})))
                }
            }),
        );
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    base
}

#[tokio::test]
async fn registry_ping_follows_token_challenges() {
    let t = setup().await;
    let url = fake_registry().await;
    let ping = |body: Value| call(&t.router, Method::POST, "/api/registries/ping", &t.admin, Some(body));
    assert_eq!(ping(json!({"URL": url, "Authentication": true, "Username": "me", "Password": "pw"})).await.0, 204);
    let (st, v) = ping(json!({"URL": url, "Authentication": true, "Username": "me", "Password": "no"})).await;
    assert_eq!(st, 400, "{v}");
    assert_eq!(ping(json!({"URL": url})).await.0, 400, "anonymous");
    assert_eq!(ping(json!({"URL": "http://127.0.0.1:1"})).await.0, 502);
    // A stored registry's password is reused when none is given.
    let (_, r) = call(
        &t.router,
        Method::POST,
        "/api/registries",
        &t.admin,
        Some(json!({"Name": "r", "Type": 3, "URL": url, "Authentication": true, "Username": "me", "Password": "pw"})),
    )
    .await;
    assert_eq!(ping(json!({"Id": r["Id"]})).await.0, 204);
    let (_, u) = call(
        &t.router,
        Method::POST,
        "/api/users",
        &t.admin,
        Some(json!({"Username": "dev", "Password": "dev-password-123", "Role": 2})),
    )
    .await;
    assert!(u["Id"].is_i64());
    let dev = login(&t.router, "dev", "dev-password-123").await;
    assert_eq!(call(&t.router, Method::POST, "/api/registries/ping", &dev, Some(json!({"Id": r["Id"]}))).await.0, 403);
}

#[tokio::test]
async fn effective_access_and_environment_summary() {
    let t = setup().await;
    let mk = |name: &str| json!({"name": name, "kind": "docker", "url": t.url});
    let (_, a) = call(&t.router, Method::POST, "/api/crane/environments", &t.admin, Some(mk("a"))).await;
    let (_, b) = call(&t.router, Method::POST, "/api/crane/environments", &t.admin, Some(mk("b"))).await;
    let (a, b) = (a["id"].as_i64().unwrap(), b["id"].as_i64().unwrap());
    let (_, u) = call(
        &t.router,
        Method::POST,
        "/api/users",
        &t.admin,
        Some(json!({"Username": "dev", "Password": "dev-password-123", "Role": 2})),
    )
    .await;
    let uid = u["Id"].as_i64().unwrap();
    let (_, team) = call(&t.router, Method::POST, "/api/teams", &t.admin, Some(json!({"Name": "ops"}))).await;
    let tid = team["Id"].as_i64().unwrap();
    call(
        &t.router,
        Method::POST,
        "/api/team_memberships",
        &t.admin,
        Some(json!({"UserID": uid, "TeamID": tid, "Role": 2})),
    )
    .await;
    let (s, v) = call(
        &t.router,
        Method::PUT,
        &format!("/api/endpoints/{a}"),
        &t.admin,
        Some(json!({"UserAccessPolicies": {uid.to_string(): {"RoleId": 4}}, "TeamAccessPolicies": {tid.to_string(): {"RoleId": 5}}})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");

    let dev = login(&t.router, "dev", "dev-password-123").await;
    let path = format!("/api/users/{uid}/effective-access");
    let (s, v) = call(&t.router, Method::GET, &path, &dev, None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let list = v.as_array().unwrap();
    assert_eq!(list.len(), 1, "only environment a: {v}");
    assert_eq!(list[0]["EnvironmentId"], a);
    let mut roles: Vec<(String, String)> = list[0]["Roles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["Source"].as_str().unwrap().into(), r["RoleName"].as_str().unwrap().into()))
        .collect();
    roles.sort();
    assert_eq!(roles, [("team".to_owned(), "Operator".to_owned()), ("user".into(), "Read-only user".into())]);
    assert!(list[0]["Permissions"].as_array().unwrap().iter().any(|p| p == "Operate"));
    assert_eq!(
        call(&t.router, Method::GET, "/api/users/1/effective-access", &dev, None).await.0,
        StatusCode::FORBIDDEN
    );
    let (_, all) = call(&t.router, Method::GET, "/api/users/1/effective-access", &t.admin, None).await;
    assert_eq!(all.as_array().unwrap().len(), 2);

    let (_, sum) = call(&t.router, Method::GET, "/api/endpoints/summary", &t.admin, None).await;
    assert_eq!(
        (sum["Total"].as_u64(), sum["Docker"].as_u64(), sum["Types"]["Docker"].as_u64()),
        (Some(2), Some(2), Some(2))
    );
    let (_, sum) = call(&t.router, Method::GET, "/api/endpoints/summary", &dev, None).await;
    assert_eq!(sum["Total"], 1);
    let _ = b;
}

#[tokio::test]
async fn endpoint_relations_update_groups_and_tags_atomically() {
    let t = setup().await;
    let mut ids = Vec::new();
    for n in ["a", "b"] {
        let (_, env) = call(
            &t.router,
            Method::POST,
            "/api/crane/environments",
            &t.admin,
            Some(json!({"name": n, "kind": "docker", "url": t.url})),
        )
        .await;
        ids.push(env["id"].as_i64().unwrap());
    }
    let (a, b) = (ids[0], ids[1]);
    let tag = |name: &str| {
        let r = t.router.clone();
        let admin = t.admin.clone();
        let name = name.to_owned();
        async move {
            call(&r, Method::POST, "/api/tags", &admin, Some(json!({"Name": name}))).await.1["ID"].as_i64().unwrap()
        }
    };
    let (t1, t2) = (tag("prod").await, tag("eu").await);
    let (_, g) = call(&t.router, Method::POST, "/api/endpoint_groups", &t.admin, Some(json!({"Name": "sites"}))).await;
    let gid = g["Id"].as_i64().unwrap();
    let get = |id: i64| {
        let r = t.router.clone();
        let admin = t.admin.clone();
        async move {
            let (_, e) = call(&r, Method::GET, &format!("/api/endpoints/{id}"), &admin, None).await;
            (
                e["GroupId"].as_i64().unwrap(),
                e["TagIds"].as_array().unwrap().iter().filter_map(Value::as_i64).collect::<Vec<_>>(),
            )
        }
    };
    let rel = |body: Value| {
        let r = t.router.clone();
        let admin = t.admin.clone();
        async move { call(&r, Method::PUT, "/api/endpoints/relations", &admin, Some(body)).await.0 }
    };

    // Group for one, tags for both; fields left out stay as they are.
    let body =
        json!({"Relations": {a.to_string(): {"Group": gid, "Tags": [t2, t1, t1]}, b.to_string(): {"Tags": [t1]}}});
    assert_eq!(rel(body).await, StatusCode::NO_CONTENT);
    assert_eq!(get(a).await, (gid, vec![t1, t2]));
    assert_eq!(get(b).await, (1, vec![t1]));

    // Anything unknown, and nothing changes.
    for body in [
        json!({"Relations": {a.to_string(): {"Tags": []}, "999": {"Tags": []}}}),
        json!({"Relations": {a.to_string(): {"Tags": [], "Group": 999}}}),
        json!({"Relations": {a.to_string(): {"Tags": [9999]}, b.to_string(): {"Tags": []}}}),
    ] {
        assert_eq!(rel(body).await, StatusCode::NOT_FOUND);
    }
    assert_eq!(rel(json!({"Relations": {a.to_string(): {"EdgeGroups": [1]}}})).await, StatusCode::BAD_REQUEST);
    assert_eq!(get(a).await, (gid, vec![t1, t2]), "refused requests change nothing");
    assert_eq!(get(b).await, (1, vec![t1]));

    // Administrators only.
    call(
        &t.router,
        Method::POST,
        "/api/users",
        &t.admin,
        Some(json!({"Username": "rel", "Password": "rel-password-123", "Role": 2})),
    )
    .await;
    let user = login(&t.router, "rel", "rel-password-123").await;
    let (s, _) = call(
        &t.router,
        Method::PUT,
        "/api/endpoints/relations",
        &user,
        Some(json!({"Relations": {a.to_string(): {"Tags": []}}})),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn projects_are_listed_to_users_who_reach_their_namespaces() {
    let t = setup().await;
    let kc = mock_kube_api().await;
    let (_, env) = call(
        &t.router,
        Method::POST,
        "/api/crane/environments",
        &t.admin,
        Some(json!({"name": "k", "kind": "kubernetes_kubeconfig", "url": "", "kubeconfig": kc})),
    )
    .await;
    let id = env["id"].as_i64().unwrap();
    let project = json!({
        "name": " Meritus ",
        "description": "Recruiting app",
        "environment_id": id,
        "namespaces": ["meritus", "meritus-jobs", "meritus"],
        "links": [{"label": "App", "url": "https://meritus.example.com"}]
    });
    let (s, p) = call(&t.router, Method::POST, "/api/crane/projects", &t.admin, Some(project.clone())).await;
    assert_eq!(s, StatusCode::CREATED, "{p}");
    assert_eq!(p["name"], "Meritus");
    assert_eq!(p["namespaces"], json!(["meritus", "meritus-jobs"]));
    let pid = p["id"].as_i64().unwrap();
    assert_eq!(
        call(&t.router, Method::POST, "/api/crane/projects", &t.admin, Some(project)).await.0,
        StatusCode::CONFLICT
    );
    for bad in [
        json!({"name": "x", "environment_id": id, "namespaces": []}),
        json!({"name": "x", "environment_id": id, "namespaces": ["Bad_NS"]}),
        json!({"name": "x", "environment_id": id, "namespaces": ["a"], "links": [{"label": "l", "url": "javascript:alert(1)"}]}),
        json!({"name": "", "environment_id": id, "namespaces": ["a"]}),
        json!({"name": "x", "environment_id": 999, "namespaces": ["a"]}),
    ] {
        let (s, b) = call(&t.router, Method::POST, "/api/crane/projects", &t.admin, Some(bad.clone())).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{bad} -> {b}");
    }

    // A standard user restricted to namespaces: sees the project once granted one of them,
    // and only the namespaces granted.
    let (_, u) = call(
        &t.router,
        Method::POST,
        "/api/users",
        &t.admin,
        Some(json!({"Username": "dev", "Password": "dev-password-123", "Role": 2})),
    )
    .await;
    let uid = u["Id"].as_i64().unwrap();
    call(
        &t.router,
        Method::POST,
        "/api/crane/role-bindings",
        &t.admin,
        Some(json!({"subject": {"kind": "user", "id": uid}, "scope": {"kind": "environment", "id": id}, "role": "standard_user"})),
    )
    .await;
    let dev = login(&t.router, "dev", "dev-password-123").await;
    let (s, list) = call(&t.router, Method::GET, "/api/crane/projects", &dev, None).await;
    assert_eq!((s, list), (StatusCode::OK, json!([])));
    assert_eq!(
        call(&t.router, Method::GET, &format!("/api/crane/projects/{pid}"), &dev, None).await.0,
        StatusCode::NOT_FOUND
    );
    call(
        &t.router,
        Method::PUT,
        &format!("/api/crane/environments/{id}/namespaces/meritus/access"),
        &t.admin,
        Some(json!({"users": [uid]})),
    )
    .await;
    let (_, list) = call(&t.router, Method::GET, "/api/crane/projects", &dev, None).await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["namespaces"], json!(["meritus"]));
    let (s, one) = call(&t.router, Method::GET, &format!("/api/crane/projects/{pid}"), &dev, None).await;
    assert_eq!((s, &one["name"]), (StatusCode::OK, &json!("Meritus")));
    // Only administrators change projects.
    assert_eq!(
        call(&t.router, Method::DELETE, &format!("/api/crane/projects/{pid}"), &dev, None).await.0,
        StatusCode::FORBIDDEN
    );
    let (s, upd) = call(
        &t.router,
        Method::PUT,
        &format!("/api/crane/projects/{pid}"),
        &t.admin,
        Some(json!({"name": "Meritus", "environment_id": id, "namespaces": ["meritus"]})),
    )
    .await;
    assert_eq!((s, upd["links"].clone()), (StatusCode::OK, json!([])));
    assert_eq!(
        call(&t.router, Method::DELETE, &format!("/api/crane/projects/{pid}"), &t.admin, None).await.0,
        StatusCode::NO_CONTENT
    );
}

#[tokio::test]
async fn mcp_pods_show_what_each_container_runs() {
    let t = setup().await;
    let kc = mock_kube_api().await;
    let (_, env) = call(
        &t.router,
        Method::POST,
        "/api/crane/environments",
        &t.admin,
        Some(json!({"name": "k", "kind": "kubernetes_kubeconfig", "url": "", "kubeconfig": kc})),
    )
    .await;
    let id = env["id"].as_i64().unwrap();
    let bearer = format!("Bearer {}", t.admin);
    let (_, r) = mcp(
        &t,
        &[("authorization", bearer.as_str())],
        "tools/call",
        json!({"name": "list_pods", "arguments": {"environment_id": id}}),
    )
    .await;
    let text = r["result"]["content"][0]["text"].as_str().unwrap_or_default();
    let pods: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    let a1 = pods.as_array().and_then(|p| p.iter().find(|p| p["name"] == "a1")).cloned().unwrap_or(Value::Null);
    assert_eq!(
        a1["containers"],
        json!([{"name": "web", "image": "registry.example.com/web:1.4.2", "image_id": "registry.example.com/web@sha256:abc"}]),
        "{r}"
    );
}

/// ADR 0019: projects pick resources per namespace; leaders of teams with access manage
/// the project's alert channels, limited to public addresses.
#[tokio::test]
async fn project_resources_and_leader_managed_channels() {
    let t = setup().await;
    let kc = mock_kube_api().await;
    let (_, env) = call(
        &t.router,
        Method::POST,
        "/api/crane/environments",
        &t.admin,
        Some(json!({"name": "k", "kind": "kubernetes_kubeconfig", "url": "", "kubeconfig": kc})),
    )
    .await;
    let id = env["id"].as_i64().unwrap();
    let base = json!({"name": "Meritus", "environment_id": id, "namespaces": ["meritus", "meritus-prod"]});
    let with = |resources: Value| {
        let mut p = base.clone();
        p["resources"] = resources;
        p
    };
    for bad in [
        json!([{"namespace": "other", "kind": "deployment", "name": "web"}]),
        json!([{"namespace": "meritus", "kind": "pod", "name": "web"}]),
        json!([{"namespace": "meritus", "kind": "deployment", "name": "Web_1"}]),
    ] {
        let (s, b) = call(&t.router, Method::POST, "/api/crane/projects", &t.admin, Some(with(bad.clone()))).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{bad} -> {b}");
    }
    let picks = json!([
        {"namespace": "meritus", "kind": "deployment", "name": "web"},
        {"namespace": "meritus", "kind": "cronjob", "name": "backup"},
        {"namespace": "meritus", "kind": "deployment", "name": "web"}
    ]);
    let (s, p) = call(&t.router, Method::POST, "/api/crane/projects", &t.admin, Some(with(picks))).await;
    assert_eq!(s, StatusCode::CREATED, "{p}");
    assert_eq!(
        p["resources"],
        json!([
            {"namespace": "meritus", "kind": "cronjob", "name": "backup"},
            {"namespace": "meritus", "kind": "deployment", "name": "web"}
        ]),
        "sorted and deduplicated"
    );
    let pid = p["id"].as_i64().unwrap();

    // lead leads team "devs", member is a plain member, outsider has no access at all.
    let mut ids = vec![];
    for name in ["lead", "member", "outsider"] {
        let (_, u) = call(
            &t.router,
            Method::POST,
            "/api/users",
            &t.admin,
            Some(json!({"Username": name, "Password": format!("{name}-password-123"), "Role": 2})),
        )
        .await;
        ids.push(u["Id"].as_i64().unwrap());
    }
    let (_, team) =
        call(&t.router, Method::POST, "/api/teams", &t.admin, Some(json!({"Name": "devs", "TeamLeaders": [ids[0]]})))
            .await;
    let tid = team["Id"].as_i64().unwrap();
    let (s, _) = call(
        &t.router,
        Method::POST,
        "/api/team_memberships",
        &t.admin,
        Some(json!({"UserID": ids[1], "TeamID": tid, "Role": 2})),
    )
    .await;
    assert!(s.is_success());
    call(
        &t.router,
        Method::POST,
        "/api/crane/role-bindings",
        &t.admin,
        Some(json!({"subject": {"kind": "team", "id": tid}, "scope": {"kind": "environment", "id": id}, "role": "standard_user"})),
    )
    .await;
    call(
        &t.router,
        Method::PUT,
        &format!("/api/crane/environments/{id}/namespaces/meritus/access"),
        &t.admin,
        Some(json!({"teams": [tid]})),
    )
    .await;
    let lead = login(&t.router, "lead", "lead-password-123").await;
    let member = login(&t.router, "member", "member-password-123").await;
    let outsider = login(&t.router, "outsider", "outsider-password-123").await;

    // The leader manages the project for the namespaces the team reaches.
    let (s, managed) = call(&t.router, Method::GET, "/api/crane/projects/managed", &lead, None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(managed, json!([{"id": pid, "name": "Meritus", "environmentId": id, "namespaces": ["meritus"]}]));
    assert_eq!(call(&t.router, Method::GET, "/api/crane/projects/managed", &member, None).await.1, json!([]));
    let channels = format!("/api/crane/projects/{pid}/channels");
    assert_eq!(call(&t.router, Method::GET, &channels, &member, None).await.0, StatusCode::FORBIDDEN);
    assert_eq!(call(&t.router, Method::GET, &channels, &outsider, None).await.0, StatusCode::NOT_FOUND);

    // Private targets are refused for leaders.
    for url in [
        "http://10.0.0.5/hook",
        "http://169.254.169.254/latest",
        "http://localhost:9000/x",
        "http://api.svc/x",
        "http://[::1]/x",
    ] {
        let (s, b) = call(
            &t.router,
            Method::POST,
            &channels,
            &lead,
            Some(json!({"name": "x", "url": url, "format": "google_chat"})),
        )
        .await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{url} -> {b}");
    }
    let (s, c) = call(
        &t.router,
        Method::POST,
        &channels,
        &lead,
        Some(json!({
            "name": "Meritus alerts",
            "url": "https://chat.googleapis.com/v1/spaces/AAA/messages?key=k&token=t",
            "format": "google_chat",
            "minLevel": "warning"
        })),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{c}");
    assert_eq!((c["projectId"].as_i64(), c["url"].as_str()), (Some(pid), Some("https://chat.googleapis.com/…")));
    let cid = c["id"].as_i64().unwrap();
    // The same name may exist globally and in another project, not twice in one project.
    let (s, _) = call(
        &t.router,
        Method::POST,
        &channels,
        &lead,
        Some(json!({"name": "Meritus alerts", "url": "https://example.com/h"})),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT);
    let (s, _) = call(
        &t.router,
        Method::POST,
        "/api/crane/notification-channels",
        &t.admin,
        Some(json!({"name": "Meritus alerts", "url": "http://10.0.0.5/hook"})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "administrators may target private addresses in global channels");
    let (s, u) =
        call(&t.router, Method::PUT, &format!("{channels}/{cid}"), &lead, Some(json!({"minLevel": "error"}))).await;
    assert_eq!((s, &u["minLevel"]), (StatusCode::OK, &json!("error")));
    // Not reachable through another project's path, nor through the admin-only routes.
    assert_eq!(
        call(&t.router, Method::DELETE, &format!("/api/crane/notification-channels/{cid}"), &lead, None).await.0,
        StatusCode::FORBIDDEN
    );
    let (_, all) = call(&t.router, Method::GET, "/api/crane/notification-channels", &t.admin, None).await;
    assert_eq!(all.as_array().unwrap().len(), 2);

    // Deleting the project deletes its channels.
    assert_eq!(
        call(&t.router, Method::DELETE, &format!("/api/crane/projects/{pid}"), &t.admin, None).await.0,
        StatusCode::NO_CONTENT
    );
    let (_, all) = call(&t.router, Method::GET, "/api/crane/notification-channels", &t.admin, None).await;
    assert_eq!(all.as_array().unwrap().len(), 1);
}
