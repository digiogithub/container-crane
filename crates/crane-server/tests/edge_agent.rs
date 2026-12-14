//! Docker environment behind a real **edge agent** (contract test, local Docker only):
//! edge key, association on first poll, heartbeat, the tunnel opened on demand
//! (`REQUIRED` → `ACTIVE`), Docker API calls and a snapshot through it, the idle close
//! and a second opening.
//!
//! The test starts the agent itself, because its edge key only exists once the
//! environment is created: `CRANE_TEST_EDGE_AGENT` names the agent image, run with the
//! `docker` CLI (honouring `DOCKER_HOST`/`DOCKER_CONTEXT`) on the host network, its API
//! bound to 127.0.0.1, labelled `crane.test=1` and removed at the end:
//!
//! ```text
//! CRANE_TEST_EDGE_AGENT=portainer/agent:2.27.9 DOCKER_CONTEXT=default \
//!   cargo test -p crane-server --test edge_agent -- --ignored
//! ```

use std::process::Command;
use std::time::{Duration, Instant};

use clap::Parser;
use crane_server::config::Config;
use crane_server::state::AppState;
use serde_json::{Value, json};

struct Agent(String);

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = Command::new("docker").args(["rm", "-f", &self.0]).output();
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

async fn wait_for(what: &str, secs: u64, mut f: impl AsyncFnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if f().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    panic!("timed out waiting for {what}");
}

#[tokio::test]
#[ignore = "needs CRANE_TEST_EDGE_AGENT (agent image) and a local Docker daemon"]
async fn real_edge_agent() {
    let image = std::env::var("CRANE_TEST_EDGE_AGENT").expect("CRANE_TEST_EDGE_AGENT");
    let tmp = tempfile::tempdir().unwrap();
    let pw = tmp.path().join("pw");
    std::fs::write(&pw, "admin-password-123").unwrap();
    let http = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let http_port = http.local_addr().unwrap().port();
    let tunnel = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tunnel_port = tunnel.local_addr().unwrap().port();
    let config = Config::parse_from([
        "container-crane",
        "--data",
        tmp.path().join("data").to_str().unwrap(),
        "--admin-password-file",
        pw.to_str().unwrap(),
        "--tunnel-addr",
        &format!("127.0.0.1:{tunnel_port}"),
        "--edge-tunnel-idle",
        "3",
        "--snapshot-interval",
        "0",
    ]);
    let state = AppState::open(config).await.unwrap();
    let (_stop, stop_rx) = tokio::sync::watch::channel(false);
    tokio::spawn(crane_server::tunnel::serve(state.tunnels().clone(), tunnel, stop_rx));
    let app = crane_server::api::router(state.clone());
    tokio::spawn(async move { axum::serve(http, app).await });
    let base = format!("http://127.0.0.1:{http_port}");
    let c = reqwest::Client::new();
    let jwt: Value = c
        .post(format!("{base}/api/auth"))
        .json(&json!({"Username": "admin", "Password": "admin-password-123"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let auth = format!("Bearer {}", jwt["jwt"].as_str().unwrap());
    let get = async |path: &str| -> (u16, Value) {
        let r = c.get(format!("{base}{path}")).header("Authorization", &auth).send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    };

    let env: Value = c
        .post(format!("{base}/api/crane/environments"))
        .header("Authorization", &auth)
        .json(&json!({"name": "edge", "kind": "docker_edge_agent", "url": base}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let id = env["id"].as_i64().expect("environment created");
    let key = env["edge"]["edge_key"].as_str().unwrap().to_owned();
    // The server pins the edge ID at creation; the agent is started with it.
    let edge_id = env["edge"]["edge_id"].as_str().expect("edge ID for administrators").to_owned();
    let name = format!("crane-edge-agent-test-{}", std::process::id());
    let out = Command::new("docker")
        .args(["run", "-d", "--name", &name, "--label", "crane.test=1", "--network", "host"])
        .args(["-v", "/var/run/docker.sock:/var/run/docker.sock"])
        .args(["-e", "EDGE=1", "-e", &format!("EDGE_ID={edge_id}"), "-e", &format!("EDGE_KEY={key}")])
        .args(["-e", "EDGE_INSECURE_POLL=1", "-e", "AGENT_HOST=127.0.0.1"])
        .args(["-e", &format!("AGENT_PORT={}", free_port()), &image])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let _agent = Agent(name);

    let ep = format!("/api/endpoints/{id}");
    wait_for("the first poll", 60, async || get(&ep).await.1["Heartbeat"] == true).await;
    let (_, e) = get(&ep).await;
    assert_eq!(
        (e["EdgeID"].as_str(), e["Type"].as_i64(), e["Status"].as_i64()),
        (Some(edge_id.as_str()), Some(4), Some(1))
    );

    // A Docker call opens the tunnel.
    let (s, info) = get(&format!("{ep}/docker/info")).await;
    assert_eq!(s, 200, "{info}");
    assert!(info["ServerVersion"].is_string());
    let tunnel_state = async || {
        let (_, list) = get("/api/crane/environments").await;
        list.as_array().unwrap().iter().find(|e| e["id"] == id).unwrap()["edge"]["tunnel"].clone()
    };
    assert_eq!(tunnel_state().await, "ACTIVE");
    let (s, _) = get(&format!("{ep}/docker/containers/json?all=1")).await;
    assert_eq!(s, 200);
    let r = c.post(format!("{base}{ep}/snapshot")).header("Authorization", &auth).send().await.unwrap();
    assert_eq!(r.status().as_u16(), 204);
    let (_, e) = get(&ep).await;
    assert!(e["Snapshots"][0]["DockerVersion"].is_string(), "{e}");

    // Idle close, then a second opening.
    wait_for("the idle close", 60, async || tunnel_state().await == "IDLE").await;
    let (s, v) = get(&format!("{ep}/docker/version")).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(tunnel_state().await, "ACTIVE");
}
