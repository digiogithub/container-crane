//! Docker environment behind a real **edge agent** (contract test, local Docker only):
//! edge key and the edge ID pinned at creation, heartbeat, the tunnel opened on demand
//! (`REQUIRED` → `ACTIVE`), Docker API calls and a snapshot through it, the idle close
//! and a second opening, an exec console through the tunnel, and that the agent refuses
//! unsigned requests arriving through it.
//!
//! The test starts the agent itself, because its edge key only exists once the
//! environment is created: `CRANE_TEST_EDGE_AGENT` names the agent image, run with the
//! `docker --context default` (the local daemon, whatever context is current) on the
//! host network, its API bound to 127.0.0.1, labelled `crane.test=1` and removed at
//! the end:
//!
//! ```text
//! CRANE_TEST_EDGE_AGENT=portainer/agent:2.27.9 \
//!   cargo test -p crane-server --test edge_agent -- --ignored
//! ```

use std::process::Command;
use std::time::{Duration, Instant};

use clap::Parser;
use crane_server::config::Config;
use crane_server::state::AppState;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

struct Agent(String);

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = Command::new("docker").args(["--context", "default", "rm", "-f", &self.0]).output();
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
        .args(["--context", "default", "run", "-d", "--name", &name, "--label", "crane.test=1", "--network", "host"])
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

    // An exec console through the tunnel (the agent's websocket endpoints).
    let post = async |path: String, body: Value| -> (u16, Value) {
        let r = c.post(format!("{base}{path}")).header("Authorization", &auth).json(&body).send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    };
    let cname = format!("crane-edge-console-{}", std::process::id());
    let _console = Agent(cname.clone());
    let (s, created) = post(
        format!("{ep}/docker/containers/create?name={cname}"),
        json!({"Image": "alpine:latest", "Cmd": ["sh"], "Tty": true, "OpenStdin": true, "Labels": {"crane.test": "1"}}),
    )
    .await;
    assert!((200..300).contains(&s), "{created}");
    let cid = created["Id"].as_str().unwrap().to_owned();
    let (s, _) = post(format!("{ep}/docker/containers/{cid}/start"), json!({})).await;
    assert!((200..300).contains(&s));
    let (s, exec) = post(
        format!("{ep}/docker/containers/{cid}/exec"),
        json!({"AttachStdin": true, "AttachStdout": true, "AttachStderr": true, "Tty": true, "Cmd": ["sh"]}),
    )
    .await;
    assert!((200..300).contains(&s), "{exec}");
    let exec = exec["Id"].as_str().unwrap().to_owned();
    let ws_url = format!("ws://127.0.0.1:{http_port}/api/websocket/exec?endpointId={id}&id={exec}");
    let mut req = ws_url.into_client_request().unwrap();
    req.headers_mut().insert("Authorization", auth.parse().unwrap());
    let (mut ws, _) = tokio_tungstenite::connect_async(req).await.expect("websocket upgrade");
    tokio::time::sleep(Duration::from_millis(300)).await;
    ws.send(Message::Text("echo crane-$((40+2))\n".into())).await.unwrap();
    let mut out = String::new();
    let ok = tokio::time::timeout(Duration::from_secs(20), async {
        while let Some(Ok(m)) = ws.next().await {
            match &m {
                Message::Binary(b) => out.push_str(&String::from_utf8_lossy(b)),
                Message::Text(t) => out.push_str(t.as_str()),
                _ => {}
            }
            if out.contains("crane-42") {
                return true;
            }
        }
        false
    })
    .await
    .unwrap_or(false);
    let _ = ws.send(Message::Text("exit\n".into())).await;
    assert!(ok, "exec output through the edge tunnel was: {out:?}");

    // A local process can reach the loopback port that carries the tunnel; the agent
    // still checks the signature on what comes through it (ADR 0010).
    let local = state.tunnels().local_port(id, Duration::from_secs(30)).await.unwrap();
    let raw = async |req: &str| -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut tcp = tokio::net::TcpStream::connect(("127.0.0.1", local)).await.unwrap();
        tcp.write_all(req.as_bytes()).await.unwrap();
        let mut out = Vec::new();
        let _ = tokio::time::timeout(Duration::from_secs(30), tcp.read_to_end(&mut out)).await;
        String::from_utf8_lossy(&out).lines().next().unwrap_or_default().to_owned()
    };
    let unsigned = raw("GET /info HTTP/1.1\r\nHost: agent\r\nConnection: close\r\n\r\n").await;
    assert!(unsigned.starts_with("HTTP/1.1 403"), "unsigned request through the tunnel: {unsigned}");
    let ping = raw("GET /ping HTTP/1.1\r\nHost: agent\r\nConnection: close\r\n\r\n").await;
    // Only the agent's unauthenticated ping answers without a signature.
    assert!(ping.starts_with("HTTP/1.1 204"), "{ping}");
}

/// Async mode (`EDGE_ASYNC=1`) with the real agent: it pings without a tunnel, pushes a
/// full Docker snapshot and then patches against it, and runs a queued container stop.
/// The agent runs on the default bridge network (its snapshot inspects its own
/// container by host name, which the host network breaks), so the server listens on
/// the bridge's gateway address.
#[tokio::test]
#[ignore = "needs CRANE_TEST_EDGE_AGENT (agent image), busybox:latest and a local Docker daemon"]
async fn real_async_edge_agent() {
    let image = std::env::var("CRANE_TEST_EDGE_AGENT").expect("CRANE_TEST_EDGE_AGENT");
    let out = Command::new("docker")
        .args(["--context", "default", "network", "inspect", "bridge", "-f", "{{(index .IPAM.Config 0).Gateway}}"])
        .output()
        .unwrap();
    let gateway = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    assert!(!gateway.is_empty(), "no bridge gateway");
    let tmp = tempfile::tempdir().unwrap();
    let pw = tmp.path().join("pw");
    std::fs::write(&pw, "admin-password-123").unwrap();
    let http = tokio::net::TcpListener::bind((gateway.as_str(), 0)).await.unwrap();
    let base = format!("http://{gateway}:{}", http.local_addr().unwrap().port());
    let config = Config::parse_from([
        "container-crane",
        "--data",
        tmp.path().join("data").to_str().unwrap(),
        "--admin-password-file",
        pw.to_str().unwrap(),
        "--tunnel-disabled",
        "--edge-checkin-interval",
        "2",
        "--edge-async-snapshot-interval",
        "4",
        "--snapshot-interval",
        "0",
    ]);
    let state = AppState::open(config).await.unwrap();
    let app = crane_server::api::router(state.clone());
    tokio::spawn(async move { axum::serve(http, app).await });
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
        .json(&json!({"name": "edge-async", "kind": "docker_edge_agent", "url": base}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let id = env["id"].as_i64().expect("environment created");
    let key = env["edge"]["edge_key"].as_str().unwrap().to_owned();
    let edge_id = env["edge"]["edge_id"].as_str().unwrap().to_owned();

    let pid = std::process::id();
    let target = format!("crane-async-target-{pid}");
    let out = Command::new("docker")
        .args(["--context", "default", "run", "-d", "--name", &target, "--label", "crane.test=1"])
        .args(["busybox:latest", "sleep", "600"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let _target = Agent(target.clone());
    let name = format!("crane-edge-async-test-{pid}");
    let out = Command::new("docker")
        .args(["--context", "default", "run", "-d", "--name", &name, "--label", "crane.test=1"])
        .args(["-v", "/var/run/docker.sock:/var/run/docker.sock"])
        .args(["-e", "EDGE=1", "-e", "EDGE_ASYNC=1", "-e", &format!("EDGE_ID={edge_id}")])
        .args(["-e", &format!("EDGE_KEY={key}"), "-e", "EDGE_INSECURE_POLL=1", &image])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let _agent = Agent(name);

    // The agent's first request comes after its 60 s fail-safe ping interval.
    let ep = format!("/api/endpoints/{id}");
    wait_for("the first async ping", 90, async || get(&ep).await.1["Edge"]["AsyncMode"] == true).await;
    let (_, e) = get(&ep).await;
    assert_eq!((e["Heartbeat"].as_bool(), e["Status"].as_i64()), (Some(true), Some(1)), "{e}");
    let docker = format!("{ep}/docker");
    let running = async |name: &str| -> Option<bool> {
        let (s, list) = get(&format!("{docker}/containers/json?all=1")).await;
        (s == 200).then_some(())?;
        let c = list.as_array()?.iter().find(|c| c["Names"][0] == format!("/{name}"))?.clone();
        Some(c["State"] == "running")
    };
    wait_for("a snapshot listing the target", 30, async || running(&target).await == Some(true)).await;
    let (_, e) = get(&ep).await;
    assert!(e["Snapshots"][0]["ContainerCount"].as_i64().unwrap_or(0) >= 2, "{e}");

    // A stop is queued, run by the agent, and seen in a later (patched) snapshot.
    let r =
        c.post(format!("{base}{docker}/containers/{target}/stop")).header("Authorization", &auth).send().await.unwrap();
    assert_eq!(r.status().as_u16(), 202);
    wait_for("the agent to stop the target", 30, async || {
        let out = Command::new("docker")
            .args(["--context", "default", "inspect", "-f", "{{.State.Running}}", &target])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim() == "false"
    })
    .await;
    wait_for("a snapshot showing it stopped", 30, async || running(&target).await == Some(false)).await;
}
