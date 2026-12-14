//! Registry browsing against an in-process mock registry that asks for Bearer tokens
//! (realm on the same server), pages its catalog with `Link` headers and serves an
//! index, an image manifest and its config blob.

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::State;
use axum::http::{Method, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use clap::Parser;
use crane_server::config::Config;
use crane_server::state::AppState;
use serde_json::{Value, json};
use tower::ServiceExt;

const USER: &str = "robot";
const PASS: &str = "registry-secret";
const IMAGE_DIGEST: &str = "sha256:1111111111111111111111111111111111111111111111111111111111111111";
const CONFIG_DIGEST: &str = "sha256:2222222222222222222222222222222222222222222222222222222222222222";
const INDEX_DIGEST: &str = "sha256:3333333333333333333333333333333333333333333333333333333333333333";

#[derive(Default)]
struct Mock {
    base: String,
    scopes: Vec<String>,
    deleted: Vec<String>,
    allow_delete: bool,
}
type Shared = Arc<Mutex<Mock>>;

fn json_response(status: StatusCode, v: Value, headers: &[(&'static str, String)]) -> Response {
    let mut r = (status, v.to_string()).into_response();
    r.headers_mut().insert("content-type", "application/json".parse().unwrap());
    for (k, val) in headers {
        r.headers_mut().insert(*k, val.parse().unwrap());
    }
    r
}

async fn handler(State(m): State<Shared>, req: Request<Body>) -> Response {
    let mut mock = m.lock().unwrap();
    let path = req.uri().path().to_owned();
    let query = req.uri().query().unwrap_or_default().to_owned();
    if path == "/token" {
        let expected = format!("Basic {}", base64_of(&format!("{USER}:{PASS}")));
        if req.headers().get("authorization").and_then(|h| h.to_str().ok()) != Some(expected.as_str()) {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        let scope = query.split('&').find_map(|p| p.strip_prefix("scope=")).unwrap_or_default();
        let scope = scope.replace("%3A", ":").replace("%2F", "/").replace("%2A", "*");
        mock.scopes.push(scope.clone());
        // One token per scope, as real token servers grant.
        return json_response(StatusCode::OK, json!({"token": format!("tok:{scope}")}), &[]);
    }
    let scope = if path == "/v2/_catalog" {
        "registry:catalog:*".to_owned()
    } else {
        let repo = path.trim_start_matches("/v2/").split("/manifests/").next().unwrap().split("/tags/").next().unwrap();
        let repo = repo.split("/blobs/").next().unwrap();
        format!("repository:{repo}:{}", if req.method() == Method::DELETE { "delete" } else { "pull" })
    };
    if req.headers().get("authorization").and_then(|h| h.to_str().ok()) != Some(&format!("Bearer tok:{scope}")) {
        let challenge = format!("Bearer realm=\"{}/token\",service=\"mock\",scope=\"{scope}\"", mock.base);
        return json_response(StatusCode::UNAUTHORIZED, json!({}), &[("www-authenticate", challenge)]);
    }
    let accept: Vec<String> =
        req.headers().get_all("accept").iter().filter_map(|h| h.to_str().ok().map(str::to_owned)).collect();
    match (req.method().clone(), path.as_str()) {
        (Method::GET, "/v2/_catalog") => {
            if query.contains("last=app%2Fapi") || query.contains("last=app/api") {
                json_response(StatusCode::OK, json!({"repositories": ["library/alpine"]}), &[])
            } else {
                let link = "</v2/_catalog?last=app%2Fapi&n=2>; rel=\"next\"".to_owned();
                json_response(StatusCode::OK, json!({"repositories": ["app/web", "app/api"]}), &[("link", link)])
            }
        }
        (Method::GET, "/v2/app/web/tags/list") => {
            if query.contains("last=") {
                json_response(StatusCode::OK, json!({"name": "app/web", "tags": ["v2"]}), &[])
            } else {
                let link = "</v2/app/web/tags/list?last=v1&n=1000>; rel=\"next\"".to_owned();
                json_response(StatusCode::OK, json!({"name": "app/web", "tags": ["latest", "v1"]}), &[("link", link)])
            }
        }
        (Method::GET, "/v2/app/web/manifests/latest") => {
            assert!(accept.iter().any(|a| a.contains("oci.image.index")), "{accept:?}");
            json_response(
                StatusCode::OK,
                json!({"schemaVersion": 2, "mediaType": "application/vnd.oci.image.index.v1+json", "manifests": [
                    {"digest": IMAGE_DIGEST, "size": 500, "platform": {"os": "linux", "architecture": "amd64"}},
                    {"digest": "sha256:4444444444444444444444444444444444444444444444444444444444444444", "size": 400,
                     "platform": {"os": "linux", "architecture": "arm64", "variant": "v8"}},
                    {"digest": "sha256:5555555555555555555555555555555555555555555555555555555555555555", "size": 300,
                     "platform": {"os": "unknown", "architecture": "unknown"}}
                ]}),
                &[("docker-content-digest", INDEX_DIGEST.into())],
            )
        }
        (Method::GET, "/v2/app/web/manifests/v1") => json_response(
            StatusCode::OK,
            json!({"schemaVersion": 2, "mediaType": "application/vnd.docker.distribution.manifest.v2+json",
                "config": {"digest": CONFIG_DIGEST, "size": 10},
                "layers": [{"digest": "sha256:a", "size": 1000}, {"digest": "sha256:b", "size": 2000}]}),
            &[("docker-content-digest", IMAGE_DIGEST.into())],
        ),
        (Method::HEAD, "/v2/app/web/manifests/v1") => {
            let mut r = StatusCode::OK.into_response();
            r.headers_mut().insert("docker-content-digest", IMAGE_DIGEST.parse().unwrap());
            r
        }
        (Method::GET, p) if p == format!("/v2/app/web/blobs/{CONFIG_DIGEST}") => json_response(
            StatusCode::OK,
            json!({"created": "2026-12-01T10:00:00Z", "os": "linux", "architecture": "amd64"}),
            &[],
        ),
        (Method::DELETE, p) if p == format!("/v2/app/web/manifests/{IMAGE_DIGEST}") => {
            if !mock.allow_delete {
                return json_response(
                    StatusCode::METHOD_NOT_ALLOWED,
                    json!({"errors": [{"code": "UNSUPPORTED"}]}),
                    &[],
                );
            }
            mock.deleted.push(IMAGE_DIGEST.into());
            StatusCode::ACCEPTED.into_response()
        }
        _ => json_response(StatusCode::NOT_FOUND, json!({"errors": [{"code": "NAME_UNKNOWN"}]}), &[]),
    }
}

fn base64_of(s: &str) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(s)
}

async fn start_mock() -> (String, Shared) {
    let shared: Shared = Arc::default();
    let app = axum::Router::new().fallback(handler).with_state(shared.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    shared.lock().unwrap().base = base.clone();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (base, shared)
}

async fn call(
    app: &axum::Router,
    method: &str,
    path: &str,
    auth: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut b = Request::builder().method(method).uri(path).header("content-type", "application/json");
    if let Some(a) = auth {
        b = b.header("Authorization", format!("Bearer {a}"));
    }
    let body = body.map(|v| Body::from(v.to_string())).unwrap_or_else(Body::empty);
    let res = app.clone().oneshot(b.body(body).unwrap()).await.unwrap();
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn login(app: &axum::Router, user: &str, password: &str) -> String {
    let (s, v) = call(app, "POST", "/api/auth", None, Some(json!({"Username": user, "Password": password}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v["jwt"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn browse_tags_manifests_and_delete() {
    let (base, mock) = start_mock().await;
    let tmp = tempfile::tempdir().unwrap();
    let cfg = Config::parse_from(["container-crane", "--data", tmp.path().to_str().unwrap(), "--no-setup-token"]);
    let app = crane_server::api::router(AppState::open(cfg).await.unwrap());
    let creds = json!({"Username": "root", "Password": "a-very-long-password"});
    assert!(call(&app, "POST", "/api/users/admin/init", None, Some(creds)).await.0.is_success());
    let admin = login(&app, "root", "a-very-long-password").await;
    let (s, v) = call(
        &app,
        "POST",
        "/api/users",
        Some(&admin),
        Some(json!({"Username": "dev", "Password": "dev-password-123", "Role": 2})),
    )
    .await;
    assert!(s.is_success(), "{v}");
    let dev = login(&app, "dev", "dev-password-123").await;
    let (s, reg) = call(
        &app,
        "POST",
        "/api/registries",
        Some(&admin),
        Some(
            json!({"Name": "mock", "Type": 3, "URL": base, "Authentication": true, "Username": USER, "Password": PASS}),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{reg}");
    let id = reg["Id"].as_i64().unwrap();
    let r = format!("/api/crane/registries/{id}");

    // Administrators only.
    assert_eq!(call(&app, "GET", &format!("{r}/catalog"), Some(&dev), None).await.0, StatusCode::FORBIDDEN);

    let (s, v) = call(&app, "GET", &format!("{r}/catalog?n=2"), Some(&admin), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v, json!({"repositories": ["app/web", "app/api"], "next": "app/api"}));
    let (s, v) = call(&app, "GET", &format!("{r}/catalog?n=2&last=app/api"), Some(&admin), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v, json!({"repositories": ["library/alpine"]}));

    let (s, v) = call(&app, "GET", &format!("{r}/tags?repository=app/web"), Some(&admin), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v, json!({"repository": "app/web", "tags": ["latest", "v1", "v2"], "truncated": false}));
    let (s, _) = call(&app, "GET", &format!("{r}/tags?repository=nope/x"), Some(&admin), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = call(&app, "GET", &format!("{r}/tags?repository=../etc"), Some(&admin), None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    let (s, v) =
        call(&app, "GET", &format!("{r}/manifest?repository=app/web&reference=latest"), Some(&admin), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["kind"], "index");
    assert_eq!(v["digest"], INDEX_DIGEST);
    let platforms: Vec<String> = v["platforms"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            format!(
                "{}/{}{}",
                p["os"].as_str().unwrap(),
                p["architecture"].as_str().unwrap(),
                p["variant"].as_str().map(|x| format!("/{x}")).unwrap_or_default()
            )
        })
        .collect();
    assert_eq!(platforms, ["linux/amd64", "linux/arm64/v8"], "attestations skipped");

    let (s, v) = call(&app, "GET", &format!("{r}/manifest?repository=app/web&reference=v1"), Some(&admin), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["kind"], "image");
    assert_eq!(v["digest"], IMAGE_DIGEST);
    assert_eq!(v["layers"], 2);
    assert_eq!(v["layersSize"], 3000);
    assert_eq!(v["created"], "2026-12-01T10:00:00Z");
    assert_eq!(v["architecture"], "amd64");

    // Deleting: refused by the registry, then allowed.
    let del = format!("{r}/manifest?repository=app/web&reference=v1");
    assert_eq!(call(&app, "DELETE", &del, Some(&dev), None).await.0, StatusCode::FORBIDDEN);
    let (s, v) = call(&app, "DELETE", &del, Some(&admin), None).await;
    assert_eq!(s, StatusCode::CONFLICT, "{v}");
    mock.lock().unwrap().allow_delete = true;
    let (s, v) = call(&app, "DELETE", &del, Some(&admin), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{v}");
    let m = mock.lock().unwrap();
    assert_eq!(m.deleted, [IMAGE_DIGEST]);
    assert!(m.scopes.contains(&"registry:catalog:*".to_owned()), "{:?}", m.scopes);
    assert!(m.scopes.contains(&"repository:app/web:delete".to_owned()), "{:?}", m.scopes);
}

#[tokio::test]
async fn management_configuration_drives_browsing() {
    let (base, _mock) = start_mock().await;
    let tmp = tempfile::tempdir().unwrap();
    let cfg = Config::parse_from(["container-crane", "--data", tmp.path().to_str().unwrap(), "--no-setup-token"]);
    let app = crane_server::api::router(AppState::open(cfg).await.unwrap());
    let creds = json!({"Username": "root", "Password": "a-very-long-password"});
    assert!(call(&app, "POST", "/api/users/admin/init", None, Some(creds)).await.0.is_success());
    let admin = login(&app, "root", "a-very-long-password").await;
    let user = json!({"Username": "dev", "Password": "dev-password-123", "Role": 2});
    assert!(call(&app, "POST", "/api/users", Some(&admin), Some(user)).await.0.is_success());
    let dev = login(&app, "dev", "dev-password-123").await;
    // Pull credentials are wrong; the management configuration carries the right ones.
    let reg = json!({"Name": "mock", "Type": 3, "URL": base, "Authentication": true, "Username": USER,
        "Password": "wrong"});
    let (s, reg) = call(&app, "POST", "/api/registries", Some(&admin), Some(reg)).await;
    assert_eq!(s, StatusCode::OK, "{reg}");
    let id = reg["Id"].as_i64().unwrap();
    let catalog = format!("/api/crane/registries/{id}/catalog");
    let configure = format!("/api/registries/{id}/configure");
    assert_eq!(call(&app, "GET", &catalog, Some(&admin), None).await.0, StatusCode::BAD_REQUEST);

    let good = json!({"Authentication": true, "Username": USER, "Password": PASS});
    assert_eq!(call(&app, "POST", &configure, Some(&dev), Some(good.clone())).await.0, StatusCode::FORBIDDEN);
    let missing = format!("/api/registries/{}/configure", id + 100);
    assert_eq!(call(&app, "POST", &missing, Some(&admin), Some(good.clone())).await.0, StatusCode::NOT_FOUND);
    let no_password = json!({"Authentication": true, "Username": USER});
    assert_eq!(call(&app, "POST", &configure, Some(&admin), Some(no_password)).await.0, StatusCode::BAD_REQUEST);
    let bad_ca = json!({"Authentication": false, "TLS": true, "TLSCACertFile": "-----BEGIN CERTIFICATE-----\nx\n"});
    assert_eq!(call(&app, "POST", &configure, Some(&admin), Some(bad_ca)).await.0, StatusCode::BAD_REQUEST);
    let half = json!({"Authentication": false, "TLS": true, "TLSCertFile": "-----BEGIN CERTIFICATE-----\nx\n"});
    assert_eq!(call(&app, "POST", &configure, Some(&admin), Some(half)).await.0, StatusCode::BAD_REQUEST);

    assert_eq!(call(&app, "POST", &configure, Some(&admin), Some(good)).await.0, StatusCode::NO_CONTENT);
    let (s, v) = call(&app, "GET", &catalog, Some(&admin), None).await;
    assert_eq!((s, &v["repositories"][0]), (StatusCode::OK, &json!("app/web")), "{v}");
    // Replacing it with anonymous access makes the registry refuse again.
    let anon = json!({"Authentication": false});
    assert_eq!(call(&app, "POST", &configure, Some(&admin), Some(anon)).await.0, StatusCode::NO_CONTENT);
    assert_eq!(call(&app, "GET", &catalog, Some(&admin), None).await.0, StatusCode::BAD_REQUEST);
    let del = format!("/api/registries/{id}");
    assert_eq!(call(&app, "DELETE", &del, Some(&admin), None).await.0, StatusCode::NO_CONTENT);
}

/// Docker Hub as far as the pull-limit probe goes: a token endpoint (anonymous, or
/// `USER`/`PASS`) and the probe manifest with the rate-limit headers.
async fn start_hub() -> String {
    async fn hub(req: Request<Body>) -> Response {
        let path = req.uri().path().to_owned();
        let auth = req.headers().get("authorization").and_then(|h| h.to_str().ok()).unwrap_or_default().to_owned();
        if path == "/token" {
            let token = if auth.is_empty() {
                "anon"
            } else if auth == format!("Basic {}", base64_of(&format!("{USER}:{PASS}"))) {
                "user"
            } else {
                return StatusCode::UNAUTHORIZED.into_response();
            };
            return json_response(StatusCode::OK, json!({"token": token}), &[]);
        }
        if path == "/v2/ratelimitpreview/test/manifests/latest" && req.method() == Method::HEAD {
            let (limit, left) =
                if auth == "Bearer user" { ("200;w=21600", "199;w=21600") } else { ("100;w=21600", "42;w=21600") };
            let mut r = StatusCode::OK.into_response();
            r.headers_mut().insert("ratelimit-limit", limit.parse().unwrap());
            r.headers_mut().insert("ratelimit-remaining", left.parse().unwrap());
            return r;
        }
        StatusCode::NOT_FOUND.into_response()
    }
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, axum::Router::new().fallback(hub)).await.unwrap() });
    base
}

#[tokio::test]
async fn docker_hub_pull_limits() {
    let hub = start_hub().await;
    let tmp = tempfile::tempdir().unwrap();
    let cfg = Config::parse_from([
        "container-crane",
        "--data",
        tmp.path().to_str().unwrap(),
        "--no-setup-token",
        "--dockerhub-endpoint",
        &hub,
    ]);
    let state = AppState::open(cfg).await.unwrap();
    let app = crane_server::api::router(state.clone());
    let creds = json!({"Username": "root", "Password": "a-very-long-password"});
    assert!(call(&app, "POST", "/api/users/admin/init", None, Some(creds)).await.0.is_success());
    let admin = login(&app, "root", "a-very-long-password").await;
    let env = state
        .store()
        .create_environment(crane_store::NewEnvironment {
            id: None,
            name: "e".into(),
            kind: crane_core::model::EnvironmentKind::Docker,
            url: "unix:///nowhere.sock".into(),
            public_url: None,
            group_id: 1,
            tag_ids: vec![],
        })
        .await
        .unwrap();
    let limits = |r: i64| format!("/api/endpoints/{}/dockerhub/{r}", env.id);
    let (s, v) = call(&app, "GET", &limits(0), Some(&admin), None).await;
    assert_eq!((s, v), (StatusCode::OK, json!({"limit": 100, "remaining": 42})));

    let hub_reg = json!({"Name": "hub", "Type": 6, "URL": "docker.io", "Authentication": true, "Username": USER, "Password": PASS});
    let (s, r) = call(&app, "POST", "/api/registries", Some(&admin), Some(hub_reg)).await;
    assert_eq!(s, StatusCode::OK, "{r}");
    let (s, v) = call(&app, "GET", &limits(r["Id"].as_i64().unwrap()), Some(&admin), None).await;
    assert_eq!((s, v), (StatusCode::OK, json!({"limit": 200, "remaining": 199})));

    let other = json!({"Name": "q", "Type": 3, "URL": "registry.example.com"});
    let (_, q) = call(&app, "POST", "/api/registries", Some(&admin), Some(other)).await;
    assert_eq!(
        call(&app, "GET", &limits(q["Id"].as_i64().unwrap()), Some(&admin), None).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(call(&app, "GET", &limits(999), Some(&admin), None).await.0, StatusCode::NOT_FOUND);
    let user = json!({"Username": "dev", "Password": "dev-password-123", "Role": 2});
    assert!(call(&app, "POST", "/api/users", Some(&admin), Some(user)).await.0.is_success());
    let dev = login(&app, "dev", "dev-password-123").await;
    assert_eq!(call(&app, "GET", &limits(0), Some(&dev), None).await.0, StatusCode::FORBIDDEN, "no access to e");
}
