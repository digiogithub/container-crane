//! Compose stacks. The full lifecycle needs a local Docker daemon with the compose
//! plugin and alpine:latest: `cargo test -p crane-server --test stacks -- --ignored`.

use std::time::Duration;

use clap::Parser;
use crane_server::config::Config;
use crane_server::state::AppState;
use serde_json::{Value, json};

struct Srv {
    base: String,
    auth: String,
    http: reqwest::Client,
    _dir: tempfile::TempDir,
}

async fn serve() -> Srv {
    let dir = tempfile::tempdir().unwrap();
    let pw = dir.path().join("pw");
    std::fs::write(&pw, "admin-password-123").unwrap();
    let data = dir.path().join("data");
    let config = Config::parse_from([
        "container-crane",
        "--data",
        data.to_str().unwrap(),
        "--admin-password-file",
        pw.to_str().unwrap(),
    ]);
    let store = crane_store::Store::in_memory().await.unwrap();
    let secrets = crane_store::crypto::SecretBox::new(&[5u8; 32]).unwrap();
    let state = AppState::from_parts(config, store, secrets).await.unwrap();
    let app = crane_server::api::router(state);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    let http = reqwest::Client::new();
    let jwt: Value = http
        .post(format!("{base}/api/auth"))
        .json(&json!({"username": "admin", "password": "admin-password-123"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    Srv { base, auth: format!("Bearer {}", jwt["jwt"].as_str().unwrap()), http, _dir: dir }
}

impl Srv {
    async fn req(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> (u16, Value) {
        let mut r = self.http.request(method, format!("{}{path}", self.base)).header("Authorization", &self.auth);
        if let Some(b) = body {
            r = r.json(&b);
        }
        let res = r.send().await.unwrap();
        let status = res.status().as_u16();
        (status, res.json().await.unwrap_or(Value::Null))
    }

    async fn env(&self, url: &str) -> i64 {
        let (_, e) = self
            .req(
                reqwest::Method::POST,
                "/api/crane/environments",
                Some(json!({"name": "d", "kind": "docker", "url": url})),
            )
            .await;
        e["id"].as_i64().unwrap()
    }

    async fn wait_status(&self, id: i64, want: i64) -> Value {
        for _ in 0..120 {
            let (_, s) = self.req(reqwest::Method::GET, &format!("/api/stacks/{id}"), None).await;
            if s["Status"] == want {
                return s;
            }
            if s["Status"] == 4 && want != 4 {
                panic!("stack failed: {s}");
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        panic!("stack {id} never reached status {want}");
    }
}

#[tokio::test]
async fn create_validates_and_reports_compose_errors() {
    let s = serve().await;
    let env = s.env("unix:///nonexistent/docker.sock").await;
    let path = format!("/api/stacks/create/standalone/string?endpointId={env}");
    let (st, _) = s.req(reqwest::Method::POST, &path, Some(json!({"Name": "bad name", "StackFileContent": "x"}))).await;
    assert_eq!(st, 400);
    let (st, _) = s.req(reqwest::Method::POST, &path, Some(json!({"Name": "ok", "StackFileContent": " "}))).await;
    assert_eq!(st, 400);
    let (st, _) = s
        .req(
            reqwest::Method::POST,
            &path,
            Some(json!({"Name": "ok", "StackFileContent": "services: {}", "Env": [{"name": "1X", "value": ""}]})),
        )
        .await;
    assert_eq!(st, 400);

    // Accepted asynchronously; the unreachable engine makes it end in the error state.
    let (st, created) = s
        .req(
            reqwest::Method::POST,
            &path,
            Some(json!({"name": "web", "stackFileContent": "services:\n  a:\n    image: alpine\n"})),
        )
        .await;
    assert_eq!(st, 200, "{created}");
    assert_eq!(created["Status"], 3);
    assert_eq!(created["Type"], 2);
    let id = created["Id"].as_i64().unwrap();
    let (st, _) = s.req(reqwest::Method::POST, &path, Some(json!({"name": "web", "stackFileContent": "x: 1"}))).await;
    assert_eq!(st, 409, "duplicate name");
    s.wait_status(id, 4).await;
    let (_, f) = s.req(reqwest::Method::GET, &format!("/api/stacks/{id}/file"), None).await;
    assert!(f["StackFileContent"].as_str().unwrap().contains("alpine"));
    let (_, list) = s.req(reqwest::Method::GET, "/api/stacks", None).await;
    assert_eq!(list.as_array().unwrap().len(), 1);
}

#[tokio::test]
#[ignore = "needs a local Docker daemon with compose and alpine:latest"]
async fn compose_lifecycle_against_local_docker() {
    let s = serve().await;
    let env = s.env("unix:///var/run/docker.sock").await;
    let name = format!("crane-test-{}", std::process::id());
    let file = "services:\n  app:\n    image: alpine:latest\n    command: [\"sleep\", \"300\"]\n    environment:\n      GREETING: ${GREETING}\n    labels:\n      crane.test: \"1\"\n";
    // Legacy endpoint shape used by older CI actions.
    let (st, created) = s
        .req(
            reqwest::Method::POST,
            &format!("/api/stacks?type=2&method=string&endpointId={env}"),
            Some(json!({"name": name, "stackFileContent": file, "env": [{"name": "GREETING", "value": "hola"}]})),
        )
        .await;
    assert_eq!(st, 200, "{created}");
    let id = created["Id"].as_i64().unwrap();
    s.wait_status(id, 1).await;

    let filter = format!("{{\"label\":[\"com.docker.compose.project={name}\"]}}");
    let containers = |all: bool| {
        let s = &s;
        let filter = filter.clone();
        async move {
            let (_, c) = s
                .req(
                    reqwest::Method::GET,
                    &format!(
                        "/api/endpoints/{env}/docker/containers/json?all={}&filters={}",
                        all as u8,
                        urlencode(&filter)
                    ),
                    None,
                )
                .await;
            c
        }
    };
    let c = containers(false).await;
    assert_eq!(c.as_array().unwrap().len(), 1, "{c}");

    let (st, _) = s.req(reqwest::Method::POST, &format!("/api/stacks/{id}/stop?endpointId={env}"), None).await;
    assert_eq!(st, 200);
    s.wait_status(id, 2).await;
    assert!(containers(false).await.as_array().unwrap().is_empty());

    let (st, _) = s
        .req(
            reqwest::Method::PUT,
            &format!("/api/stacks/{id}?endpointId={env}"),
            Some(json!({"StackFileContent": file, "Env": [{"name": "GREETING", "value": "adios"}], "Prune": true})),
        )
        .await;
    assert_eq!(st, 200);
    let (st, _) = s.req(reqwest::Method::POST, &format!("/api/stacks/{id}/stop?endpointId={env}"), None).await;
    assert_eq!(st, 409, "operation in progress");
    s.wait_status(id, 1).await;
    let c = containers(false).await;
    let cid = c[0]["Id"].as_str().unwrap();
    let (_, inspect) =
        s.req(reqwest::Method::GET, &format!("/api/endpoints/{env}/docker/containers/{cid}/json"), None).await;
    assert!(inspect["Config"]["Env"].as_array().unwrap().iter().any(|e| e == "GREETING=adios"), "{inspect}");

    let (st, _) = s.req(reqwest::Method::DELETE, &format!("/api/stacks/{id}?endpointId={env}"), None).await;
    assert_eq!(st, 204);
    assert!(containers(true).await.as_array().unwrap().is_empty());
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Private registry with htpasswd auth on local Docker (see docs/api-coverage.md):
/// `CRANE_TEST_REGISTRY=localhost:15000 CRANE_TEST_REGISTRY_USER=... CRANE_TEST_REGISTRY_PASS=...`
/// with `<registry>/crane-private:1` pushed and absent from the local image store.
#[tokio::test]
#[ignore = "needs a local private registry (CRANE_TEST_REGISTRY)"]
async fn private_registry_pulls_and_compose_deploys() {
    let (Ok(reg), Ok(user), Ok(pass)) = (
        std::env::var("CRANE_TEST_REGISTRY"),
        std::env::var("CRANE_TEST_REGISTRY_USER"),
        std::env::var("CRANE_TEST_REGISTRY_PASS"),
    ) else {
        eprintln!("CRANE_TEST_REGISTRY not set; skipping");
        return;
    };
    let image = format!("{reg}/crane-private:1");
    let s = serve().await;
    let env = s.env("unix:///var/run/docker.sock").await;
    let pull = format!("/api/endpoints/{env}/docker/images/create?fromImage={reg}/crane-private&tag=1");
    let inspect = format!("/api/endpoints/{env}/docker/images/{image}/json");
    let remove = format!("/api/endpoints/{env}/docker/images/{image}?force=1");

    // Without credentials the pull is refused.
    let (st, body) = s.req(reqwest::Method::POST, &pull, None).await;
    assert_ne!(st, 200, "{body}");
    let (st, _) = s
        .req(
            reqwest::Method::POST,
            "/api/registries",
            Some(json!({"Name": "private", "Type": 3, "URL": reg, "Authentication": true, "Username": user, "Password": pass})),
        )
        .await;
    assert_eq!(st, 200);
    let res = s.http.post(format!("{}{pull}", s.base)).header("Authorization", &s.auth).send().await.unwrap();
    assert_eq!(res.status().as_u16(), 200);
    let text = res.text().await.unwrap();
    assert!(!text.contains("\"error\""), "{text}");
    assert_eq!(s.req(reqwest::Method::GET, &inspect, None).await.0, 200);
    assert_eq!(s.req(reqwest::Method::DELETE, &remove, None).await.0, 200);

    // Compose pulls the private image with the stored credentials.
    let file = format!("services:\n  app:\n    image: {image}\n    command: [\"sleep\", \"300\"]\n");
    let (st, created) = s
        .req(
            reqwest::Method::POST,
            &format!("/api/stacks/create/standalone/string?endpointId={env}"),
            Some(json!({"Name": "cranereg", "StackFileContent": file})),
        )
        .await;
    assert_eq!(st, 200, "{created}");
    let id = created["Id"].as_i64().unwrap();
    s.wait_status(id, 1).await;
    let (st, _) = s.req(reqwest::Method::DELETE, &format!("/api/stacks/{id}?endpointId={env}"), None).await;
    assert_eq!(st, 204);
    let _ = s.req(reqwest::Method::DELETE, &remove, None).await;
}
