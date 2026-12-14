//! ECR registries: the stored access key is exchanged for a registry token through a
//! mock `GetAuthorizationToken` API (`--ecr-endpoint`); nothing reaches AWS.

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::State;
use axum::http::{Request, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use clap::Parser;
use crane_server::config::Config;
use crane_server::state::AppState;
use serde_json::{Value, json};
use tower::ServiceExt;

const ACCESS_KEY: &str = "AKIAECRTEST";
const SECRET: &str = "ecr-secret-never-sent";

#[derive(Default)]
struct Mock {
    calls: usize,
    refuse: bool,
    seen: Vec<String>,
}
type Shared = Arc<Mutex<Mock>>;

async fn handler(State(m): State<Shared>, req: Request<Body>) -> Response {
    let mut mock = m.lock().unwrap();
    mock.calls += 1;
    let h = |n: &str| req.headers().get(n).and_then(|v| v.to_str().ok()).unwrap_or_default().to_owned();
    mock.seen.extend(req.headers().iter().map(|(k, v)| format!("{k}: {}", v.to_str().unwrap_or(""))));
    assert_eq!(h("x-amz-target"), "AmazonEC2ContainerRegistry_V20150921.GetAuthorizationToken");
    assert_eq!(h("content-type"), "application/x-amz-json-1.1");
    let auth = h("authorization");
    assert!(auth.starts_with(&format!("AWS4-HMAC-SHA256 Credential={ACCESS_KEY}/")), "{auth}");
    assert!(auth.contains("/eu-west-1/ecr/aws4_request"), "{auth}");
    assert!(auth.contains("SignedHeaders=content-type;host;x-amz-date;x-amz-target"), "{auth}");
    if mock.refuse {
        return (StatusCode::BAD_REQUEST, json!({"__type": "UnrecognizedClientException", "message": "The security token included in the request is invalid."}).to_string()).into_response();
    }
    let token = base64::engine::general_purpose::STANDARD.encode(format!("AWS:ecr-token-{}", mock.calls));
    let expires = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() + 43_200;
    let body = json!({"authorizationData": [{"authorizationToken": token, "expiresAt": expires as f64,
        "proxyEndpoint": "https://123456789012.dkr.ecr.eu-west-1.amazonaws.com"}]});
    (StatusCode::OK, body.to_string()).into_response()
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

#[tokio::test]
async fn ecr_access_keys_become_cached_registry_tokens() {
    let shared: Shared = Arc::default();
    let mock = axum::Router::new().fallback(handler).with_state(shared.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, mock).await.unwrap() });

    let tmp = tempfile::tempdir().unwrap();
    let cfg = Config::parse_from([
        "container-crane",
        "--data",
        tmp.path().to_str().unwrap(),
        "--no-setup-token",
        "--ecr-endpoint",
        &endpoint,
    ]);
    let state = AppState::open(cfg).await.unwrap();
    let app = crane_server::api::router(state.clone());
    let creds = json!({"Username": "root", "Password": "a-very-long-password"});
    assert!(call(&app, "POST", "/api/users/admin/init", None, Some(creds)).await.0.is_success());
    let (_, v) =
        call(&app, "POST", "/api/auth", None, Some(json!({"Username": "root", "Password": "a-very-long-password"})))
            .await;
    let admin = v["jwt"].as_str().unwrap().to_owned();

    let (s, reg) = call(
        &app,
        "POST",
        "/api/registries",
        Some(&admin),
        Some(json!({"Name": "ecr", "Type": 7, "URL": "123456789012.dkr.ecr.eu-west-1.amazonaws.com",
            "Authentication": true, "Username": ACCESS_KEY, "Password": SECRET})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{reg}");
    let id = reg["Id"].as_i64().unwrap();
    let record = state.store().registry(id).await.unwrap();

    let a = state.registry_auth(&record).await.unwrap().unwrap();
    assert_eq!((a.username.as_str(), a.password.as_str()), ("AWS", "ecr-token-1"));
    // Cached: no second call.
    let a = state.registry_auth(&record).await.unwrap().unwrap();
    assert_eq!(a.password, "ecr-token-1");
    assert_eq!(shared.lock().unwrap().calls, 1);
    assert!(shared.lock().unwrap().seen.iter().all(|h| !h.contains(SECRET)), "the secret key is never sent");

    // Changing the registry forgets the token.
    let (s, _) =
        call(&app, "PUT", &format!("/api/registries/{id}"), Some(&admin), Some(json!({"Name": "ecr-2"}))).await;
    assert_eq!(s, StatusCode::OK);
    let a = state.registry_auth(&record).await.unwrap().unwrap();
    assert_eq!(a.password, "ecr-token-2");

    // A refused key: ping reports it; the aggregate credential list skips the registry.
    shared.lock().unwrap().refuse = true;
    let (s, v) = call(
        &app,
        "POST",
        "/api/registries/ping",
        Some(&admin),
        Some(json!({"Type": 7, "URL": "123456789012.dkr.ecr.eu-west-1.amazonaws.com", "Authentication": true,
            "Username": ACCESS_KEY, "Password": "wrong"})),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    assert!(v.to_string().contains("security token"), "{v}");
    crane_server::ecr::forget(id);
    assert!(state.registry_auths().await.unwrap().is_empty());

    // Addresses that are not ECR are refused before any call.
    let (s, _) = call(
        &app,
        "POST",
        "/api/registries/ping",
        Some(&admin),
        Some(
            json!({"Type": 7, "URL": "registry.example.com", "Authentication": true, "Username": "a", "Password": "b"}),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
}
