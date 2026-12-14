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
                    {"Id": "a", "State": "running", "Status": "Up 1 hour (healthy)"},
                    {"Id": "b", "State": "exited", "Status": "Exited (0)"}
                ]))
            }),
        )
        .route("/images/json", get(|| async { axum::Json(json!([{"Id": "i1"}, {"Id": "i2"}, {"Id": "i3"}])) }))
        .route("/volumes", get(|| async { axum::Json(json!({"Volumes": [{"Name": "v"}]})) }))
        .route("/containers/create", post(|| async { (StatusCode::CREATED, axum::Json(json!({"Id": "new"}))) }));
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
                axum::Json(json!({"kind": "PodList", "items": [
                    {"metadata": {"name": "a1", "namespace": "team-a"}},
                    {"metadata": {"name": "b1", "namespace": "team-b"}},
                    {"metadata": {"name": "d1", "namespace": "default"}}
                ]}))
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
