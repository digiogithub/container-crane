//! Pod exec over websocket against a throwaway local cluster (k3s in Docker, k3d, kind).
//! Needs `CRANE_TEST_KUBECONFIG` and a running pod `team-a/shell` with `sh`:
//! `kubectl create ns team-a && kubectl -n team-a run shell --image=alpine -- sleep 3600`.

use std::time::Duration;

use clap::Parser;
use crane_server::config::Config;
use crane_server::state::AppState;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

#[tokio::test]
#[ignore = "needs CRANE_TEST_KUBECONFIG pointing at a throwaway cluster"]
async fn pod_exec_round_trip_over_websocket() {
    if std::env::var_os("CRANE_TEST_KUBECONFIG").is_none() {
        eprintln!("CRANE_TEST_KUBECONFIG not set; skipping");
        return;
    }
    let kubeconfig = std::fs::read_to_string(std::env::var("CRANE_TEST_KUBECONFIG").expect("CRANE_TEST_KUBECONFIG"))
        .expect("kubeconfig readable");
    let dir = tempfile::tempdir().unwrap();
    let pw = dir.path().join("pw");
    std::fs::write(&pw, "admin-password-123").unwrap();
    let config = Config::parse_from(["container-crane", "--admin-password-file", pw.to_str().unwrap()]);
    let store = crane_store::Store::in_memory().await.unwrap();
    let secrets = crane_store::crypto::SecretBox::new(&[4u8; 32]).unwrap();
    let state = AppState::from_parts(config, store, secrets).await.unwrap();
    let app = crane_server::api::router(state);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("127.0.0.1:{}", l.local_addr().unwrap().port());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });

    let http = reqwest::Client::new();
    let jwt: Value = http
        .post(format!("http://{base}/api/auth"))
        .json(&json!({"Username": "admin", "Password": "admin-password-123"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let auth = format!("Bearer {}", jwt["jwt"].as_str().unwrap());
    let env: Value = http
        .post(format!("http://{base}/api/crane/environments"))
        .header("Authorization", &auth)
        .json(&json!({"name": "k3s", "kind": "kubernetes_kubeconfig", "url": "", "kubeconfig": kubeconfig}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let id = env["id"].as_i64().expect("environment created");

    let mut req = format!("ws://{base}/api/websocket/pod?endpointId={id}&namespace=team-a&podName=shell&command=sh")
        .into_client_request()
        .unwrap();
    req.headers_mut().insert("Authorization", auth.parse().unwrap());
    let (mut ws, _) = tokio_tungstenite::connect_async(req).await.expect("websocket upgrade");
    ws.send(Message::Text(r#"{"type":"resize","cols":120,"rows":40}"#.into())).await.unwrap();
    ws.send(Message::Text("echo crane-$((40+2)); stty size\n".into())).await.unwrap();
    let mut out = String::new();
    let ok = tokio::time::timeout(Duration::from_secs(20), async {
        while let Some(Ok(m)) = ws.next().await {
            if let Message::Binary(b) = m {
                out.push_str(&String::from_utf8_lossy(&b));
                if out.contains("crane-42") && out.contains("40 120") {
                    return true;
                }
            }
        }
        false
    })
    .await
    .unwrap_or(false);
    let _ = ws.send(Message::Text("exit\n".into())).await;
    assert!(ok, "output was: {out:?}");
}
