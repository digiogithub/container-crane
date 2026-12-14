//! Docker environments behind a standard agent: certificate pinning on creation, signed
//! requests, and refusal when the agent's certificate changes. The agent is a local fake
//! that checks the authentication headers.

use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use clap::Parser;
use crane_server::config::Config;
use crane_server::state::AppState;
use serde_json::{Value, json};
use tower::ServiceExt;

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
    let res = app
        .clone()
        .oneshot(b.body(body.map(|v| Body::from(v.to_string())).unwrap_or_else(Body::empty)).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

/// Fake agent on 127.0.0.1 with a fresh self-signed certificate; accepts only `key`.
async fn fake_agent(key: String) -> u16 {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let cert = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    let tls = axum_server::tls_rustls::RustlsConfig::from_pem(
        cert.cert.pem().into_bytes(),
        cert.signing_key.serialize_pem().into_bytes(),
    )
    .await
    .unwrap();
    let app = axum::Router::new().fallback(move |headers: HeaderMap, uri: axum::http::Uri| {
        let key = key.clone();
        async move {
            let pk = headers.get("x-portaineragent-publickey").and_then(|v| v.to_str().ok());
            let sig = headers.get("x-portaineragent-signature").and_then(|v| v.to_str().ok());
            if pk != Some(key.as_str()) || sig.is_none_or(str::is_empty) {
                return (StatusCode::FORBIDDEN, axum::Json(json!({"message": "Unauthorized"})));
            }
            match uri.path() {
                "/info" => (StatusCode::OK, axum::Json(json!({"ID": "agent-engine", "Name": "behind-agent"}))),
                "/containers/json" => (StatusCode::OK, axum::Json(json!([]))),
                _ => (StatusCode::NOT_FOUND, axum::Json(json!({"message": "not found"}))),
            }
        }
    });
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = axum_server::from_tcp_rustls(listener, tls).unwrap();
    tokio::spawn(async move { server.serve(app.into_make_service()).await });
    port
}

#[tokio::test]
async fn agent_environment_is_pinned_and_signed() {
    let tmp = tempfile::tempdir().unwrap();
    let pw = tmp.path().join("pw");
    std::fs::write(&pw, "admin-password-123").unwrap();
    let data = tmp.path().join("data");
    let config = Config::parse_from([
        "container-crane",
        "--data",
        data.to_str().unwrap(),
        "--admin-password-file",
        pw.to_str().unwrap(),
    ]);
    let state = AppState::open(config.clone()).await.unwrap();
    let app = crane_server::api::router(state.clone());
    let (_, jwt) =
        call(&app, "POST", "/api/auth", None, Some(json!({"Username": "admin", "Password": "admin-password-123"})))
            .await;
    let admin = jwt["jwt"].as_str().unwrap().to_owned();

    let port = fake_agent(state.agent_public_key()).await;
    let (s, env) = call(
        &app,
        "POST",
        "/api/crane/environments",
        Some(&admin),
        Some(json!({"name": "remote", "kind": "docker_agent", "url": format!("tcp://127.0.0.1:{port}")})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{env}");
    assert_eq!(env["tls_enabled"], true);
    let id = env["id"].as_i64().unwrap();

    let (s, info) = call(&app, "GET", &format!("/api/endpoints/{id}/docker/info"), Some(&admin), None).await;
    assert_eq!(s, StatusCode::OK, "{info}");
    assert_eq!(info["Name"], "behind-agent");
    let (_, endpoint) = call(&app, "GET", &format!("/api/endpoints/{id}"), Some(&admin), None).await;
    assert_eq!(endpoint["Type"], 2);

    // The key survives restarts (agents pinned it).
    let reopened = AppState::open(config).await.unwrap();
    assert_eq!(reopened.agent_public_key(), state.agent_public_key());

    // A different certificate at the same address is refused.
    state.store().set_environment_config(id, &json!({"agent_cert_sha256": "00".repeat(32)})).await.unwrap();
    state.forget_engine(id);
    let (s, _) = call(&app, "GET", &format!("/api/endpoints/{id}/docker/info"), Some(&admin), None).await;
    assert!(s.is_server_error() || s.is_client_error(), "{s}");
    assert_ne!(s, StatusCode::OK);

    // Compose stacks are refused clearly for now.
    let (s, body) = call(
        &app,
        "POST",
        &format!("/api/stacks/create/standalone/string?endpointId={id}"),
        Some(&admin),
        Some(json!({"Name": "x", "StackFileContent": "services: {}"})),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{body}");
}

/// Contract test against a real agent container (local Docker only):
/// `docker run -d -p 127.0.0.1:19001:9001 -v /var/run/docker.sock:/var/run/docker.sock <agent image>`
/// then `CRANE_TEST_AGENT=tcp://127.0.0.1:19001 cargo test -p crane-server --test agent -- --ignored`.
#[tokio::test]
#[ignore = "needs a local agent container (CRANE_TEST_AGENT)"]
async fn real_agent_accepts_our_signature() {
    let Ok(url) = std::env::var("CRANE_TEST_AGENT") else {
        eprintln!("CRANE_TEST_AGENT not set; skipping");
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let pw = tmp.path().join("pw");
    std::fs::write(&pw, "admin-password-123").unwrap();
    let state = AppState::open(Config::parse_from([
        "container-crane",
        "--data",
        tmp.path().join("data").to_str().unwrap(),
        "--admin-password-file",
        pw.to_str().unwrap(),
    ]))
    .await
    .unwrap();
    let app = crane_server::api::router(state);
    let (_, jwt) =
        call(&app, "POST", "/api/auth", None, Some(json!({"Username": "admin", "Password": "admin-password-123"})))
            .await;
    let admin = jwt["jwt"].as_str().unwrap().to_owned();
    let (s, env) = call(
        &app,
        "POST",
        "/api/crane/environments",
        Some(&admin),
        Some(json!({"name": "a", "kind": "docker_agent", "url": url})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{env}");
    let id = env["id"].as_i64().unwrap();
    for path in ["info", "version", "containers/json?all=1"] {
        let (s, body) = call(&app, "GET", &format!("/api/endpoints/{id}/docker/{path}"), Some(&admin), None).await;
        assert_eq!(s, StatusCode::OK, "{path}: {body}");
    }
    let (s, snap) = call(&app, "POST", &format!("/api/endpoints/{id}/snapshot"), Some(&admin), None).await;
    assert!(s.is_success(), "{snap}");
}
