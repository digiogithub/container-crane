//! Websocket exec bridge against the real local Docker daemon (throwaway container).
//! Run explicitly: `cargo test -p crane-server --test exec_ws -- --ignored`.

use std::time::Duration;

use clap::Parser;
use crane_server::config::Config;
use crane_server::state::AppState;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

async fn serve() -> (String, String) {
    let dir = tempfile::tempdir().unwrap();
    let pw = dir.path().join("pw");
    std::fs::write(&pw, "admin-password-123").unwrap();
    let config = Config::parse_from(["container-crane", "--admin-password-file", pw.to_str().unwrap()]);
    let store = crane_store::Store::in_memory().await.unwrap();
    let secrets = crane_store::crypto::SecretBox::new(&[3u8; 32]).unwrap();
    let state = AppState::from_parts(config, store, secrets).await.unwrap();
    let app = crane_server::api::router(state);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("127.0.0.1:{}", l.local_addr().unwrap().port());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    std::mem::forget(dir);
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
    (base, jwt["jwt"].as_str().unwrap().to_owned())
}

#[tokio::test]
#[ignore = "needs a local Docker daemon and the alpine:latest image"]
async fn exec_round_trip_over_websocket() {
    let (base, jwt) = serve().await;
    let http = reqwest::Client::new();
    let auth = format!("Bearer {jwt}");
    let env: Value = http
        .post(format!("http://{base}/api/crane/environments"))
        .header("Authorization", &auth)
        .json(&json!({"name": "local", "kind": "docker", "url": "unix:///var/run/docker.sock"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let docker = format!("http://{base}/api/endpoints/{}/docker", env["id"]);
    let name = format!("crane-exec-test-{}", std::process::id());
    let created: Value = http
        .post(format!("{docker}/containers/create?name={name}"))
        .header("Authorization", &auth)
        .json(&json!({"Image": "alpine:latest", "Cmd": ["sleep", "60"], "Labels": {"crane.test": "1"}}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let cid = created["Id"].as_str().expect("container created").to_owned();
    let cleanup = || {
        let (http, docker, auth, cid) = (http.clone(), docker.clone(), auth.clone(), cid.clone());
        async move {
            let _ =
                http.delete(format!("{docker}/containers/{cid}?force=1")).header("Authorization", &auth).send().await;
        }
    };
    http.post(format!("{docker}/containers/{cid}/start")).header("Authorization", &auth).send().await.unwrap();
    let exec: Value = http
        .post(format!("{docker}/containers/{cid}/exec"))
        .header("Authorization", &auth)
        .json(&json!({"AttachStdin": true, "AttachStdout": true, "AttachStderr": true, "Tty": true, "Cmd": ["sh"]}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let exec_id = exec["Id"].as_str().unwrap();

    let mut req =
        format!("ws://{base}/api/websocket/exec?endpointId={}&id={exec_id}", env["id"]).into_client_request().unwrap();
    req.headers_mut().insert("Authorization", auth.parse().unwrap());
    let (mut ws, _) = tokio_tungstenite::connect_async(req).await.expect("websocket upgrade");
    ws.send(Message::Text(r#"{"type":"resize","cols":100,"rows":30}"#.into())).await.unwrap();
    ws.send(Message::Text("echo crane-$((40+2))\n".into())).await.unwrap();
    let mut out = String::new();
    let found = tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(Ok(m)) = ws.next().await {
            if let Message::Binary(b) = m {
                out.push_str(&String::from_utf8_lossy(&b));
                if out.contains("crane-42") {
                    return true;
                }
            }
        }
        false
    })
    .await
    .unwrap_or(false);
    let _ = ws.send(Message::Text("exit\n".into())).await;
    cleanup().await;
    assert!(found, "output was: {out:?}");
}

#[tokio::test]
#[ignore = "needs a local Docker daemon and the alpine:latest image"]
async fn attach_round_trip_over_websocket() {
    let (base, jwt) = serve().await;
    let http = reqwest::Client::new();
    let auth = format!("Bearer {jwt}");
    let env: Value = http
        .post(format!("http://{base}/api/crane/environments"))
        .header("Authorization", &auth)
        .json(&json!({"name": "local", "kind": "docker", "url": "unix:///var/run/docker.sock"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let docker = format!("http://{base}/api/endpoints/{}/docker", env["id"]);
    let name = format!("crane-attach-test-{}", std::process::id());
    let created: Value = http
        .post(format!("{docker}/containers/create?name={name}"))
        .header("Authorization", &auth)
        .json(&json!({"Image": "alpine:latest", "Cmd": ["sh"], "Tty": true, "OpenStdin": true, "Labels": {"crane.test": "1"}}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let cid = created["Id"].as_str().expect("container created").to_owned();
    http.post(format!("{docker}/containers/{cid}/start")).header("Authorization", &auth).send().await.unwrap();

    // Unknown containers fail before the upgrade.
    let mut bad = format!("ws://{base}/api/websocket/attach?endpointId={}&id=nope-{}", env["id"], std::process::id())
        .into_client_request()
        .unwrap();
    bad.headers_mut().insert("Authorization", auth.parse().unwrap());
    assert!(tokio_tungstenite::connect_async(bad).await.is_err());

    let mut req =
        format!("ws://{base}/api/websocket/attach?endpointId={}&id={name}", env["id"]).into_client_request().unwrap();
    req.headers_mut().insert("Authorization", auth.parse().unwrap());
    let (mut ws, _) = tokio_tungstenite::connect_async(req).await.expect("websocket upgrade");
    ws.send(Message::Text(r#"{"type":"resize","cols":90,"rows":20}"#.into())).await.unwrap();
    ws.send(Message::Text("echo attach-$((40+2)); stty size\n".into())).await.unwrap();
    let mut out = String::new();
    let found = tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(Ok(m)) = ws.next().await {
            if let Message::Binary(b) = m {
                out.push_str(&String::from_utf8_lossy(&b));
                if out.contains("attach-42") && out.contains("20 90") {
                    return true;
                }
            }
        }
        false
    })
    .await
    .unwrap_or(false);
    let _ = http.delete(format!("{docker}/containers/{cid}?force=1")).header("Authorization", &auth).send().await;
    assert!(found, "output was: {out:?}");
}
