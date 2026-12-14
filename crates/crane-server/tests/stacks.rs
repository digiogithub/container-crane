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
    serve_with(&[]).await
}

async fn serve_with(extra: &[&str]) -> Srv {
    let dir = tempfile::tempdir().unwrap();
    let pw = dir.path().join("pw");
    std::fs::write(&pw, "admin-password-123").unwrap();
    let data = dir.path().join("data");
    let mut args = vec![
        "container-crane".to_owned(),
        "--data".into(),
        data.to_str().unwrap().into(),
        "--admin-password-file".into(),
        pw.to_str().unwrap().into(),
    ];
    args.extend(extra.iter().map(|a| a.to_string()));
    let config = Config::parse_from(args);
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
            Some(json!({"name": name, "stackFileContent": file, "env": [{"name": "GREETING", "value": "hola"}],
                "Webhook": HOOK.to_uppercase()})),
        )
        .await;
    assert_eq!(st, 200, "{created}");
    assert_eq!(created["Webhook"], HOOK);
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

    // The stack webhook (no credentials) re-pulls and redeploys the stored file.
    let hook = |h: &str| s.http.post(format!("{}/api/stacks/webhooks/{h}", s.base)).send();
    assert_eq!(hook(HOOK).await.unwrap().status().as_u16(), 202);
    s.wait_status(id, 1).await;
    assert_eq!(containers(false).await.as_array().unwrap().len(), 1);
    let (st, _) = s
        .req(reqwest::Method::PUT, &format!("/api/stacks/{id}?endpointId={env}"), Some(json!({"Webhook": "nope"})))
        .await;
    assert_eq!(st, 400);
    let (st, v) =
        s.req(reqwest::Method::PUT, &format!("/api/stacks/{id}?endpointId={env}"), Some(json!({"Webhook": ""}))).await;
    assert_eq!(st, 200, "{v}");
    s.wait_status(id, 1).await;
    assert_eq!(hook(HOOK).await.unwrap().status().as_u16(), 404);

    let (st, _) = s.req(reqwest::Method::DELETE, &format!("/api/stacks/{id}?endpointId={env}"), None).await;
    assert_eq!(st, 204);
    assert!(containers(true).await.as_array().unwrap().is_empty());
}

const HOOK: &str = "3f2b6c1e-8a4d-4c2e-9b7f-1d2e3f4a5b6c";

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

/// A fake engine that is a Swarm manager (only `/info` is needed).
async fn swarm_engine(dir: &std::path::Path, manager: bool) -> String {
    let sock = dir.join(if manager { "swarm.sock" } else { "plain.sock" });
    let info = json!({"Swarm": {"ControlAvailable": manager, "Cluster": {"ID": "swarm-1"}}});
    let app = axum::Router::new().route("/info", axum::routing::get(move || async move { axum::Json(info.clone()) }));
    let l = tokio::net::UnixListener::bind(&sock).unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    format!("unix://{}", sock.display())
}

/// Swarm stacks run `docker stack deploy/rm` with the variables in the environment; a
/// fake `docker` binary records what it was given.
#[tokio::test]
#[cfg(unix)]
async fn swarm_stacks_run_stack_deploy() {
    use std::os::unix::fs::PermissionsExt;
    let tools = tempfile::tempdir().unwrap();
    let log = tools.path().join("calls.log");
    let bin = tools.path().join("docker");
    std::fs::write(&bin, format!("#!/bin/sh\necho \"$* GREETING=$GREETING HOST=$DOCKER_HOST\" >> {}\n", log.display()))
        .unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let s = serve_with(&["--docker-bin", bin.to_str().unwrap()]).await;
    let env = s.env(&swarm_engine(tools.path(), true).await).await;
    let plain = s.env(&swarm_engine(tools.path(), false).await).await;
    let file = "services:\n  web:\n    image: nginx:alpine\n";
    let body = json!({"Name": "web", "SwarmID": "swarm-1", "StackFileContent": file,
        "Env": [{"name": "GREETING", "value": "hi"}, {"name": "DOCKER_HOST", "value": "tcp://evil:2375"}]});

    let (st, e) = s
        .req(reqwest::Method::POST, &format!("/api/stacks/create/swarm/string?endpointId={plain}"), Some(body.clone()))
        .await;
    assert_eq!(st, 400, "not a manager: {e}");
    let mut wrong = body.clone();
    wrong["SwarmID"] = json!("other");
    let (st, _) =
        s.req(reqwest::Method::POST, &format!("/api/stacks/create/swarm/string?endpointId={env}"), Some(wrong)).await;
    assert_eq!(st, 400, "SwarmID mismatch");

    let (st, created) =
        s.req(reqwest::Method::POST, &format!("/api/stacks/create/swarm/string?endpointId={env}"), Some(body)).await;
    assert_eq!(st, 200, "{created}");
    assert_eq!((created["Type"].as_i64(), created["SwarmId"].as_str()), (Some(1), Some("swarm-1")));
    let id = created["Id"].as_i64().unwrap();
    s.wait_status(id, 1).await;
    let calls = std::fs::read_to_string(&log).unwrap();
    assert!(calls.contains("stack deploy --compose-file"), "{calls}");
    assert!(calls.contains("--with-registry-auth") && calls.contains(" web GREETING=hi"), "{calls}");
    assert!(!calls.contains("evil"), "DOCKER_* variables are not overridable: {calls}");

    // Update with prune, stop (stack rm), delete.
    let (st, _) = s
        .req(
            reqwest::Method::PUT,
            &format!("/api/stacks/{id}?endpointId={env}"),
            Some(json!({"Prune": true, "PullImage": true})),
        )
        .await;
    assert_eq!(st, 200);
    s.wait_status(id, 1).await;
    let (st, _) = s.req(reqwest::Method::POST, &format!("/api/stacks/{id}/stop?endpointId={env}"), None).await;
    assert_eq!(st, 200);
    s.wait_status(id, 2).await;
    let (st, _) = s.req(reqwest::Method::DELETE, &format!("/api/stacks/{id}?endpointId={env}"), None).await;
    assert_eq!(st, 204);
    let calls = std::fs::read_to_string(&log).unwrap();
    assert!(calls.contains("--prune --resolve-image always web"), "{calls}");
    assert_eq!(calls.matches("stack rm web").count(), 2, "{calls}");
}

/// Migrating deploys on the target first, then removes the stack from the source.
#[tokio::test]
#[cfg(unix)]
async fn migrate_moves_a_stack_between_environments() {
    use std::os::unix::fs::PermissionsExt;
    let tools = tempfile::tempdir().unwrap();
    let log = tools.path().join("calls.log");
    let bin = tools.path().join("docker");
    std::fs::write(&bin, format!("#!/bin/sh\necho \"$DOCKER_HOST $*\" >> {}\n", log.display())).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let s = serve_with(&["--docker-bin", bin.to_str().unwrap()]).await;
    let a = s.env(&swarm_engine(tools.path(), false).await).await;
    let b = s.env(&swarm_engine(tools.path(), true).await).await;
    let body = json!({"Name": "web", "StackFileContent": "services:\n  web:\n    image: nginx:alpine\n"});
    let (st, created) =
        s.req(reqwest::Method::POST, &format!("/api/stacks/create/standalone/string?endpointId={a}"), Some(body)).await;
    assert_eq!(st, 200, "{created}");
    let id = created["Id"].as_i64().unwrap();
    s.wait_status(id, 1).await;

    let path = format!("/api/stacks/{id}/migrate?endpointId={a}");
    let (st, _) = s.req(reqwest::Method::POST, &path, Some(json!({"EndpointID": a}))).await;
    assert_eq!(st, 400, "same place");
    let (st, v) = s.req(reqwest::Method::POST, &path, Some(json!({"EndpointID": b, "Name": "web2"}))).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!((v["EndpointId"].as_i64(), v["Name"].as_str()), (Some(b), Some("web2")));
    let calls = std::fs::read_to_string(&log).unwrap();
    let lines: Vec<&str> = calls.lines().collect();
    let up_b = lines.iter().position(|l| l.contains("swarm.sock") && l.contains("-p web2") && l.contains(" up "));
    let down_a = lines.iter().position(|l| l.contains("plain.sock") && l.contains("-p web") && l.contains(" down"));
    assert!(matches!((up_b, down_a), (Some(u), Some(d)) if u < d), "{calls}");
    let (_, got) = s.req(reqwest::Method::GET, &format!("/api/stacks/{id}"), None).await;
    assert_eq!(got["EndpointId"], b);
}

/// Swarm stacks against a real single-node swarm. Start one (local Docker, throwaway):
///
/// ```sh
/// docker run -d --privileged --name crane-swarm -l crane.test=1 -e DOCKER_TLS_CERTDIR= \
///   -p 127.0.0.1:12375:2375 docker:27-dind
/// docker exec crane-swarm docker swarm init
/// docker save alpine:latest | docker exec -i crane-swarm docker load
/// CRANE_TEST_SWARM=tcp://127.0.0.1:12375 cargo test -p crane-server --test stacks real_swarm -- --ignored
/// ```
#[tokio::test]
#[ignore = "needs a real swarm manager (CRANE_TEST_SWARM)"]
async fn real_swarm_stack_lifecycle() {
    let Ok(url) = std::env::var("CRANE_TEST_SWARM") else {
        eprintln!("CRANE_TEST_SWARM not set; skipping");
        return;
    };
    let _ = tracing_subscriber::fmt().with_test_writer().try_init();
    let s = serve().await;
    let env = s.env(&url).await;
    let get = |path: String| {
        let s = &s;
        async move { s.req(reqwest::Method::GET, &path, None).await }
    };
    let (st, swarm) = get(format!("/api/endpoints/{env}/docker/swarm")).await;
    assert_eq!(st, 200, "{swarm}");
    let swarm_id = swarm["ID"].as_str().unwrap().to_owned();

    let name = format!("cranesw{}", std::process::id());
    let file = "version: \"3.8\"\nservices:\n  app:\n    image: alpine:latest\n    command: [\"sleep\", \"3000\"]\n    environment:\n      GREETING: ${GREETING}\n    deploy:\n      replicas: 2\n      labels:\n        crane.test: \"1\"\n";
    let (st, created) = s
        .req(
            reqwest::Method::POST,
            &format!("/api/stacks/create/swarm/string?endpointId={env}"),
            Some(json!({"Name": name, "SwarmID": swarm_id, "StackFileContent": file,
                "Env": [{"name": "GREETING", "value": "hola"}]})),
        )
        .await;
    assert_eq!(st, 200, "{created}");
    let id = created["Id"].as_i64().unwrap();
    s.wait_status(id, 1).await;

    let filter = urlencode(&format!("{{\"label\":[\"com.docker.stack.namespace={name}\"]}}"));
    let service = || {
        let f = filter.clone();
        async move {
            let (st, svc) = get(format!("/api/endpoints/{env}/docker/services?filters={f}")).await;
            assert_eq!(st, 200, "{svc}");
            svc
        }
    };
    let svc = service().await;
    assert_eq!(svc.as_array().unwrap().len(), 1, "{svc}");
    assert_eq!(svc[0]["Spec"]["Mode"]["Replicated"]["Replicas"], 2);
    let envs = &svc[0]["Spec"]["TaskTemplate"]["ContainerSpec"]["Env"];
    assert!(envs.as_array().unwrap().iter().any(|e| e == "GREETING=hola"), "{envs}");
    // Tasks become running on the single node.
    let sid = svc[0]["ID"].as_str().unwrap().to_owned();
    let tf = urlencode(&format!("{{\"service\":[\"{sid}\"],\"desired-state\":[\"running\"]}}"));
    let mut running = 0;
    for _ in 0..120 {
        let (_, tasks) = get(format!("/api/endpoints/{env}/docker/tasks?filters={tf}")).await;
        running = tasks.as_array().unwrap().iter().filter(|t| t["Status"]["State"] == "running").count();
        if running == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert_eq!(running, 2, "both replicas run");
    let (st, nodes) = get(format!("/api/endpoints/{env}/docker/nodes")).await;
    assert_eq!((st, nodes.as_array().map(Vec::len)), (200, Some(1)), "{nodes}");

    // Update the variables: the service spec changes.
    let (st, upd) = s
        .req(
            reqwest::Method::PUT,
            &format!("/api/stacks/{id}?endpointId={env}"),
            Some(json!({"StackFileContent": file, "Env": [{"name": "GREETING", "value": "adios"}], "Prune": true})),
        )
        .await;
    assert_eq!(st, 200, "{upd}");
    s.wait_status(id, 1).await;
    let svc = service().await;
    let envs = &svc[0]["Spec"]["TaskTemplate"]["ContainerSpec"]["Env"];
    assert!(envs.as_array().unwrap().iter().any(|e| e == "GREETING=adios"), "{envs}");

    // Stop removes the services; start brings them back; delete removes everything.
    let (st, _) = s.req(reqwest::Method::POST, &format!("/api/stacks/{id}/stop?endpointId={env}"), None).await;
    assert_eq!(st, 200);
    s.wait_status(id, 2).await;
    assert!(service().await.as_array().unwrap().is_empty());
    let (st, _) = s.req(reqwest::Method::POST, &format!("/api/stacks/{id}/start?endpointId={env}"), None).await;
    assert_eq!(st, 200);
    s.wait_status(id, 1).await;
    assert_eq!(service().await.as_array().unwrap().len(), 1);
    let (st, _) = s.req(reqwest::Method::DELETE, &format!("/api/stacks/{id}?endpointId={env}"), None).await;
    assert_eq!(st, 204);
    assert!(service().await.as_array().unwrap().is_empty());
}

/// The Docker CLI through the proxy (`DOCKER_HOST=tcp://<crane>/api/endpoints/<id>/docker`,
/// credentials in `config.json` `HttpHeaders`): `run` attaches and `exec` starts over
/// hijacked (`Upgrade: tcp`) connections, with stdin. Needs local Docker and alpine.
#[tokio::test]
#[ignore = "needs a local Docker daemon with alpine:latest"]
async fn docker_cli_attach_and_exec_through_the_proxy() {
    let s = serve().await;
    let env = s.env("unix:///var/run/docker.sock").await;
    let cfg = tempfile::tempdir().unwrap();
    std::fs::write(cfg.path().join("config.json"), json!({"HttpHeaders": {"Authorization": s.auth}}).to_string())
        .unwrap();
    let host = format!("{}/api/endpoints/{env}/docker", s.base.replace("http://", "tcp://"));
    let cfg_path = cfg.path().to_path_buf();
    let docker = move |args: Vec<String>, stdin: Option<&'static str>| {
        let host = host.clone();
        let cfg_path = cfg_path.clone();
        tokio::task::spawn_blocking(move || {
            use std::process::{Command, Stdio};
            let mut child = Command::new("docker")
                .args(&args)
                .env("DOCKER_HOST", host)
                .env("DOCKER_CONFIG", cfg_path)
                .env_remove("DOCKER_CONTEXT")
                .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            if let Some(input) = stdin {
                use std::io::Write;
                child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
            }
            let out = child.wait_with_output().unwrap();
            let text = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
            (out.status.success(), text)
        })
    };
    let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let name = format!("crane-hijack-{}", std::process::id());
    let (ok, out) =
        docker(a(&["run", "--rm", "-l", "crane.test=1", "alpine:latest", "echo", "from-run"]), None).await.unwrap();
    assert!(ok && out.contains("from-run"), "{out}");
    let (ok, out) =
        docker(a(&["run", "-d", "--name", &name, "-l", "crane.test=1", "alpine:latest", "sleep", "120"]), None)
            .await
            .unwrap();
    assert!(ok, "{out}");
    let (ok, out) = docker(a(&["exec", "-i", &name, "sh", "-c", "cat; echo end"]), Some("typed\n")).await.unwrap();
    let _ = docker(a(&["rm", "-f", &name]), None).await;
    assert!(ok && out.contains("typed") && out.contains("end"), "{out}");
}
