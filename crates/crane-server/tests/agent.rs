//! Docker and Kubernetes environments behind a standard agent: platform detection and
//! certificate pinning on creation, signed requests, and refusal when the agent's
//! certificate changes. The agent is a local fake that checks the authentication headers.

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
/// `platform` is what its `/ping` reports (`1` Docker, `2` Kubernetes).
async fn fake_agent(key: String, platform: &'static str) -> u16 {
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
            let platform_header = [("Portainer-Agent", "2.27.9"), ("Portainer-Agent-Platform", platform)];
            if uri.path() == "/ping" {
                return (StatusCode::NO_CONTENT, platform_header, axum::Json(Value::Null));
            }
            let pk = headers.get("x-portaineragent-publickey").and_then(|v| v.to_str().ok());
            let sig = headers.get("x-portaineragent-signature").and_then(|v| v.to_str().ok());
            if pk != Some(key.as_str()) || sig.is_none_or(str::is_empty) {
                return (StatusCode::FORBIDDEN, platform_header, axum::Json(json!({"message": "Unauthorized"})));
            }
            let (status, body) = match (platform, uri.path()) {
                ("1", "/info") => (StatusCode::OK, json!({"ID": "agent-engine", "Name": "behind-agent"})),
                ("1", "/containers/json") => (StatusCode::OK, json!([])),
                ("2", "/kubernetes/version") => (
                    StatusCode::OK,
                    json!({"major": "1", "minor": "33", "gitVersion": "v1.33.6+fake", "gitCommit": "", "gitTreeState": "",
                           "buildDate": "", "goVersion": "", "compiler": "", "platform": "linux/amd64"}),
                ),
                ("2", "/kubernetes/api/v1/nodes") => {
                    (StatusCode::OK, json!({"kind": "NodeList", "apiVersion": "v1", "metadata": {}, "items": [{"metadata": {"name": "n1"}}]}))
                }
                ("2", "/kubernetes/api/v1/namespaces") => (
                    StatusCode::OK,
                    json!({"kind": "NamespaceList", "apiVersion": "v1", "metadata": {}, "items": [{"metadata": {"name": "behind-agent"}}]}),
                ),
                _ => (StatusCode::NOT_FOUND, json!({"message": "not found"})),
            };
            (status, platform_header, axum::Json(body))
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
    // Stand-in for the docker CLI: asks the engine (through DOCKER_HOST, the relay) for
    // its info and keeps the answer next to the stack.
    let docker = tmp.path().join("docker");
    std::fs::write(
        &docker,
        "#!/bin/sh\ncurl -sf --unix-socket \"${DOCKER_HOST#unix://}\" http://docker/info > \"$HOME/relay-info.json\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&docker, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let config = Config::parse_from([
        "container-crane",
        "--data",
        data.to_str().unwrap(),
        "--admin-password-file",
        pw.to_str().unwrap(),
        "--docker-bin",
        docker.to_str().unwrap(),
    ]);
    let state = AppState::open(config.clone()).await.unwrap();
    let app = crane_server::api::router(state.clone());
    let (_, jwt) =
        call(&app, "POST", "/api/auth", None, Some(json!({"Username": "admin", "Password": "admin-password-123"})))
            .await;
    let admin = jwt["jwt"].as_str().unwrap().to_owned();

    let port = fake_agent(state.agent_public_key(), "1").await;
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

    // Compose runs against the agent through a local relay (signed, pinned requests).
    let (s, stack) = call(
        &app,
        "POST",
        &format!("/api/stacks/create/standalone/string?endpointId={id}"),
        Some(&admin),
        Some(json!({"Name": "x", "StackFileContent": "services: {}"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{stack}");
    let sid = stack["Id"].as_i64().unwrap();
    let mut st = Value::Null;
    for _ in 0..50 {
        st = call(&app, "GET", &format!("/api/stacks/{sid}"), Some(&admin), None).await.1;
        if st["Status"] != 3 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(st["Status"], 1, "{st}");
    let seen: Value =
        serde_json::from_slice(&std::fs::read(data.join(format!("compose/{sid}/relay-info.json"))).unwrap()).unwrap();
    assert_eq!(seen["Name"], "behind-agent");

    // The key survives restarts (agents pinned it).
    let reopened = AppState::open(config).await.unwrap();
    assert_eq!(reopened.agent_public_key(), state.agent_public_key());

    // A different certificate at the same address is refused.
    state.store().set_environment_config(id, &json!({"agent_cert_sha256": "00".repeat(32)})).await.unwrap();
    state.forget_engine(id);
    let (s, _) = call(&app, "GET", &format!("/api/endpoints/{id}/docker/info"), Some(&admin), None).await;
    assert!(s.is_server_error() || s.is_client_error(), "{s}");
    assert_ne!(s, StatusCode::OK);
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

#[tokio::test]
async fn kubernetes_agent_is_detected_and_proxied() {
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
    let app = crane_server::api::router(state.clone());
    let (_, jwt) =
        call(&app, "POST", "/api/auth", None, Some(json!({"Username": "admin", "Password": "admin-password-123"})))
            .await;
    let admin = jwt["jwt"].as_str().unwrap().to_owned();
    let port = fake_agent(state.agent_public_key(), "2").await;

    // Compatible creation: type 2 is "an agent"; the ping says it runs on Kubernetes.
    let url = format!("127.0.0.1:{port}");
    let (ct, body) = multipart(&[("Name", "k8s-agent"), ("EndpointCreationType", "2"), ("URL", &url)]);
    let req = Request::post("/api/endpoints")
        .header("content-type", ct)
        .header("Authorization", format!("Bearer {admin}"))
        .body(Body::from(body))
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let endpoint: Value =
        serde_json::from_slice(&axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(status, StatusCode::OK, "{endpoint}");
    assert_eq!(endpoint["Type"], 6, "{endpoint}");
    let id = endpoint["Id"].as_i64().unwrap();
    let config = state.store().environment_config(id).await.unwrap();
    assert_eq!(config["agent_cert_sha256"].as_str().map(str::len), Some(64));
    assert_eq!(config["agent_version"], "2.27.9");

    // The Kubernetes API goes through `<agent>/kubernetes`, signed.
    let (s, list) =
        call(&app, "GET", &format!("/api/endpoints/{id}/kubernetes/api/v1/namespaces"), Some(&admin), None).await;
    assert_eq!(s, StatusCode::OK, "{list}");
    assert_eq!(list["items"][0]["metadata"]["name"], "behind-agent");
    let (s, snap) = call(&app, "POST", &format!("/api/endpoints/{id}/snapshot"), Some(&admin), None).await;
    assert!(s.is_success(), "{snap}");
    let (_, endpoint) = call(&app, "GET", &format!("/api/endpoints/{id}"), Some(&admin), None).await;
    assert_eq!(endpoint["Status"], 1, "{endpoint}");

    // The native API with kind docker_agent also follows the agent's platform.
    let (s, env) = call(
        &app,
        "POST",
        "/api/crane/environments",
        Some(&admin),
        Some(json!({"name": "native", "kind": "docker_agent", "url": format!("https://127.0.0.1:{port}")})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{env}");
    assert_eq!(env["kind"], "kubernetes_agent");
    assert_eq!(env["url"], format!("tcp://127.0.0.1:{port}"));

    // Helm needs direct API access, which agents do not give.
    let (s, _) = call(&app, "GET", &format!("/api/endpoints/{id}/kubernetes/helm"), Some(&admin), None).await;
    assert_ne!(s, StatusCode::OK);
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

    // Real compose through the relay to the agent (needs `alpine:latest` on that engine).
    let compose = "services:\n  sleeper:\n    image: alpine:latest\n    command: [\"sleep\", \"300\"]\n    labels: [\"crane.test=1\"]\n";
    let (s, stack) = call(
        &app,
        "POST",
        &format!("/api/stacks/create/standalone/string?endpointId={id}"),
        Some(&admin),
        Some(json!({"Name": "crane-agent-test", "StackFileContent": compose})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{stack}");
    let sid = stack["Id"].as_i64().unwrap();
    let mut st = Value::Null;
    for _ in 0..300 {
        st = call(&app, "GET", &format!("/api/stacks/{sid}"), Some(&admin), None).await.1;
        if st["Status"] != 3 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    assert_eq!(st["Status"], 1, "{st}");
    let filter =
        "containers/json?filters=%7B%22label%22%3A%5B%22com.docker.compose.project%3Dcrane-agent-test%22%5D%7D";
    let (_, list) = call(&app, "GET", &format!("/api/endpoints/{id}/docker/{filter}"), Some(&admin), None).await;
    assert_eq!(list.as_array().map(Vec::len), Some(1), "{list}");
    let (s, _) = call(&app, "DELETE", &format!("/api/stacks/{sid}"), Some(&admin), None).await;
    assert!(s.is_success());
    let (_, list) = call(&app, "GET", &format!("/api/endpoints/{id}/docker/{filter}"), Some(&admin), None).await;
    assert_eq!(list.as_array().map(Vec::len), Some(0), "{list}");
}

/// Swarm through a real agent running as a global service (local Docker only):
/// ```sh
/// docker run -d --name crane-swarm-agent --label crane.test=1 --privileged \
///   -p 127.0.0.1:19901:9001 docker:27-dind
/// docker exec crane-swarm-agent docker swarm init
/// docker save <agent image> alpine:latest | docker exec -i crane-swarm-agent docker load
/// docker exec crane-swarm-agent docker network create --driver overlay --attachable agent_net
/// docker exec crane-swarm-agent docker service create --name agent --network agent_net \
///   --mode global -e AGENT_CLUSTER_ADDR=tasks.agent -e AGENT_SECRET=swarm-test-secret \
///   --publish mode=host,target=9001,published=9001 \
///   --mount type=bind,src=/var/run/docker.sock,dst=/var/run/docker.sock \
///   --mount type=bind,src=/var/lib/docker/volumes,dst=/var/lib/docker/volumes <agent image>
/// ```
/// then `CRANE_TEST_SWARM_AGENT=tcp://127.0.0.1:19901 CRANE_TEST_SWARM_AGENT_SECRET=swarm-test-secret
/// cargo test -p crane-server --test agent -- --ignored swarm`.
#[tokio::test]
#[ignore = "needs a Swarm with the agent as a global service (CRANE_TEST_SWARM_AGENT)"]
async fn swarm_stack_through_the_agent() {
    let (Ok(url), Ok(secret)) =
        (std::env::var("CRANE_TEST_SWARM_AGENT"), std::env::var("CRANE_TEST_SWARM_AGENT_SECRET"))
    else {
        eprintln!("CRANE_TEST_SWARM_AGENT not set; skipping");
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
        "--agent-secret",
        &secret,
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
        Some(json!({"name": "swarm", "kind": "docker_agent", "url": url})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{env}");
    let id = env["id"].as_i64().unwrap();
    let (s, swarm) = call(&app, "GET", &format!("/api/endpoints/{id}/docker/swarm"), Some(&admin), None).await;
    assert_eq!(s, StatusCode::OK, "{swarm}");
    let swarm_id = swarm["ID"].as_str().unwrap().to_owned();
    for path in ["nodes", "services", "tasks"] {
        let (s, body) = call(&app, "GET", &format!("/api/endpoints/{id}/docker/{path}"), Some(&admin), None).await;
        assert_eq!(s, StatusCode::OK, "{path}: {body}");
    }

    let file = "services:\n  app:\n    image: alpine:latest\n    command: [\"sleep\", \"300\"]\n    deploy:\n      replicas: 2\n";
    let (s, stack) = call(
        &app,
        "POST",
        &format!("/api/stacks/create/swarm/string?endpointId={id}"),
        Some(&admin),
        Some(json!({"Name": "crane-swarm-agent", "SwarmID": swarm_id, "StackFileContent": file})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{stack}");
    let sid = stack["Id"].as_i64().unwrap();
    let wait = |want: i64| {
        let app = app.clone();
        let admin = admin.clone();
        async move {
            let mut st = Value::Null;
            for _ in 0..300 {
                st = call(&app, "GET", &format!("/api/stacks/{sid}"), Some(&admin), None).await.1;
                if st["Status"] == want {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            }
            assert_eq!(st["Status"], want, "{st}");
        }
    };
    wait(1).await;
    let filter = "services?filters=%7B%22label%22%3A%5B%22com.docker.stack.namespace%3Dcrane-swarm-agent%22%5D%7D";
    let (_, services) = call(&app, "GET", &format!("/api/endpoints/{id}/docker/{filter}"), Some(&admin), None).await;
    assert_eq!(services.as_array().map(Vec::len), Some(1), "{services}");
    assert_eq!(services[0]["Spec"]["Mode"]["Replicated"]["Replicas"], 2);

    // Stop removes the services (and waits for the network); start deploys again.
    let (s, _) = call(&app, "POST", &format!("/api/stacks/{sid}/stop?endpointId={id}"), Some(&admin), None).await;
    assert_eq!(s, StatusCode::OK);
    wait(2).await;
    let (_, services) = call(&app, "GET", &format!("/api/endpoints/{id}/docker/{filter}"), Some(&admin), None).await;
    assert_eq!(services.as_array().map(Vec::len), Some(0), "{services}");
    let (s, _) = call(&app, "POST", &format!("/api/stacks/{sid}/start?endpointId={id}"), Some(&admin), None).await;
    assert_eq!(s, StatusCode::OK);
    wait(1).await;
    let (s, _) = call(&app, "DELETE", &format!("/api/stacks/{sid}?endpointId={id}"), Some(&admin), None).await;
    assert!(s.is_success());
    let (_, services) = call(&app, "GET", &format!("/api/endpoints/{id}/docker/{filter}"), Some(&admin), None).await;
    assert_eq!(services.as_array().map(Vec::len), Some(0), "{services}");
}

/// Calls on a container of another Swarm node, without naming the node: the server finds
/// it. Two docker:27-dind nodes on one network (manager publishes 9001 on
/// 127.0.0.1:19902), the agent as a global service as in `swarm_stack_through_the_agent`,
/// and `docker run -d --name on-worker alpine:latest sleep 600` on the worker; then
/// `CRANE_TEST_SWARM2_AGENT=tcp://127.0.0.1:19902 CRANE_TEST_SWARM_AGENT_SECRET=... \
/// cargo test -p crane-server --test agent -- --ignored other_node`.
#[tokio::test]
#[ignore = "needs a two-node Swarm with the agent (CRANE_TEST_SWARM2_AGENT)"]
async fn containers_on_another_node_are_reached() {
    let (Ok(url), Ok(secret)) =
        (std::env::var("CRANE_TEST_SWARM2_AGENT"), std::env::var("CRANE_TEST_SWARM_AGENT_SECRET"))
    else {
        eprintln!("CRANE_TEST_SWARM2_AGENT not set; skipping");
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
        "--agent-secret",
        &secret,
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
        Some(json!({"name": "swarm2", "kind": "docker_agent", "url": url})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{env}");
    let d = format!("/api/endpoints/{}/docker", env["id"].as_i64().unwrap());
    let (s, c) = call(&app, "GET", &format!("{d}/containers/on-worker/json"), Some(&admin), None).await;
    assert_eq!(s, StatusCode::OK, "{c}");
    let cid = c["Id"].as_str().unwrap().to_owned();
    let (s, ex) = call(
        &app,
        "POST",
        &format!("{d}/containers/{cid}/exec"),
        Some(&admin),
        Some(json!({"Cmd": ["true"], "AttachStdout": true})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{ex}");
    let exec = ex["Id"].as_str().unwrap();
    let (s, _) =
        call(&app, "POST", &format!("{d}/exec/{exec}/start"), Some(&admin), Some(json!({"Detach": true}))).await;
    assert_eq!(s, StatusCode::OK);
    let (s, info) = call(&app, "GET", &format!("{d}/exec/{exec}/json"), Some(&admin), None).await;
    assert_eq!(s, StatusCode::OK, "{info}");
    assert_eq!(info["ContainerID"], cid.as_str());
}

/// Container console (exec with resize, and attach) through a real agent: agents do not
/// pass hijacked connections, so the server uses their websocket endpoints. Same target
/// as `real_agent_accepts_our_signature` (`CRANE_TEST_AGENT`, needs `alpine:latest`).
#[tokio::test]
#[ignore = "needs a local agent container (CRANE_TEST_AGENT)"]
async fn console_through_the_agent() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;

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
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("127.0.0.1:{}", l.local_addr().unwrap().port());
    let app = crane_server::api::router(state);
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });

    let http = reqwest::Client::new();
    let post = |path: String, body: Value, auth: Option<String>| {
        let mut r = http.post(format!("http://{base}{path}")).json(&body);
        if let Some(a) = auth {
            r = r.header("Authorization", a);
        }
        async move {
            let res = r.send().await.unwrap();
            let status = res.status();
            let text = res.text().await.unwrap();
            (status, serde_json::from_str::<Value>(&text).unwrap_or(Value::String(text)))
        }
    };
    let (_, jwt) = post("/api/auth".into(), json!({"Username": "admin", "Password": "admin-password-123"}), None).await;
    let auth = format!("Bearer {}", jwt["jwt"].as_str().unwrap());
    let (_, env) = post(
        "/api/crane/environments".into(),
        json!({"name": "a", "kind": "docker_agent", "url": url}),
        Some(auth.clone()),
    )
    .await;
    let id = env["id"].as_i64().expect("environment created");
    let docker = |p: &str| format!("/api/endpoints/{id}/docker{p}");

    let (s, c) = post(
        docker("/containers/create?name=crane-agent-console"),
        json!({"Image": "alpine:latest", "Cmd": ["sh"], "Tty": true, "OpenStdin": true, "Labels": {"crane.test": "1"}}),
        Some(auth.clone()),
    )
    .await;
    assert!(s.is_success(), "{c}");
    let cid = c["Id"].as_str().unwrap().to_owned();
    let (s, _) = post(docker(&format!("/containers/{cid}/start")), json!({}), Some(auth.clone())).await;
    assert!(s.is_success());
    let (s, e) = post(
        docker(&format!("/containers/{cid}/exec")),
        json!({"AttachStdin": true, "AttachStdout": true, "AttachStderr": true, "Tty": true, "Cmd": ["sh"]}),
        Some(auth.clone()),
    )
    .await;
    assert!(s.is_success(), "{e}");
    let exec = e["Id"].as_str().unwrap().to_owned();

    let open = |path: String| {
        let mut req = format!("ws://{base}{path}").into_client_request().unwrap();
        req.headers_mut().insert("Authorization", auth.parse().unwrap());
        async move { tokio_tungstenite::connect_async(req).await.expect("websocket upgrade").0 }
    };
    let read_until = |mut ws: tokio_tungstenite::WebSocketStream<_>, wanted: Vec<&'static str>| async move {
        let mut out = String::new();
        let ok = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            while let Some(Ok(m)) = ws.next().await {
                if let Message::Binary(b) = &m {
                    out.push_str(&String::from_utf8_lossy(b));
                } else if let Message::Text(t) = &m {
                    out.push_str(t.as_str());
                }
                if wanted.iter().all(|w| out.contains(w)) {
                    return true;
                }
            }
            false
        })
        .await
        .unwrap_or(false);
        (ok, out, ws)
    };

    let mut ws = open(format!("/api/websocket/exec?endpointId={id}&id={exec}")).await;
    ws.send(Message::Text(r#"{"type":"resize","cols":120,"rows":40}"#.into())).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    ws.send(Message::Text("echo crane-$((40+2)); stty size\n".into())).await.unwrap();
    let (ok, out, mut ws) = read_until(ws, vec!["crane-42", "40 120"]).await;
    let _ = ws.send(Message::Text("exit\n".into())).await;
    assert!(ok, "exec output was: {out:?}");

    let mut ws = open(format!("/api/websocket/attach?endpointId={id}&id={cid}")).await;
    ws.send(Message::Text("echo attached-$((1+1))\n".into())).await.unwrap();
    let (ok, out, _) = read_until(ws, vec!["attached-2"]).await;
    assert!(ok, "attach output was: {out:?}");

    let res = http
        .delete(format!("http://{base}{}", docker(&format!("/containers/{cid}?force=1"))))
        .header("Authorization", &auth)
        .send()
        .await
        .unwrap();
    assert!(res.status().is_success());
}
