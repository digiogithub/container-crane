//! End to end without Docker: an edge environment is created, a stand-in agent polls
//! it, opens the tunnel with a small SSH client written against the protocol (the real
//! agent is covered by `tests/edge_agent.rs`), and Docker API calls reach a fake agent
//! API through it.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use base64::Engine as _;
use clap::Parser;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{Mutex, mpsc};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tower::ServiceExt;

use super::ssh::{self, PacketReader, PacketWriter, Rd, put_str, put_u32};
use crate::config::Config;
use crate::state::AppState;

async fn call(
    app: &axum::Router,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> (StatusCode, HeaderMap, Value) {
    let mut b = Request::builder().method(method).uri(path).header("content-type", "application/json");
    for (k, v) in headers {
        b = b.header(*k, *v);
    }
    let res = app
        .clone()
        .oneshot(b.body(body.map(|v| Body::from(v.to_string())).unwrap_or_else(Body::empty)).unwrap())
        .await
        .unwrap();
    let (status, headers) = (res.status(), res.headers().clone());
    let bytes = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
    (status, headers, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

/// Agent API stand-in: plain HTTP, checks our public key header.
async fn fake_agent_api(key: String) -> u16 {
    let app = axum::Router::new().fallback(move |headers: HeaderMap, uri: axum::http::Uri| {
        let key = key.clone();
        async move {
            let pk = headers.get("x-portaineragent-publickey").and_then(|v| v.to_str().ok());
            if pk != Some(key.as_str()) || headers.get("x-portaineragent-signature").is_none() {
                return (StatusCode::FORBIDDEN, axum::Json(json!({"message": "Unauthorized"})));
            }
            match uri.path() {
                "/info" => (StatusCode::OK, axum::Json(json!({"Name": "behind-edge", "ServerVersion": "27.0"}))),
                // Larger than a channel window: flow control must kick in.
                "/big" => (StatusCode::OK, axum::Json(json!({"data": "x".repeat(5 * 1024 * 1024)}))),
                _ => (StatusCode::NOT_FOUND, axum::Json(json!({"message": "not found"}))),
            }
        }
    });
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(l, app).await });
    port
}

/// Minimal tunnel client: websocket, SSH handshake (client side), password login,
/// `config`, then serves the channels the server opens by dialling their address.
async fn tunnel_client(
    url: &str,
    fingerprint: &str,
    credentials: &str,
    local_port: u16,
    agent_port: u16,
) -> Result<(), String> {
    let mut req = url.into_client_request().unwrap();
    req.headers_mut().insert("sec-websocket-protocol", super::PROTOCOL.parse().unwrap());
    let (ws, _) = tokio_tungstenite::connect_async(req).await.map_err(|e| e.to_string())?;
    let (mut sink, mut stream) = ws.split();
    let (ours, theirs) = tokio::io::duplex(1 << 20);
    let (mut from_ssh, mut to_ssh) = tokio::io::split(theirs);
    tokio::spawn(async move {
        while let Some(Ok(m)) = stream.next().await {
            if let Message::Binary(b) = m
                && to_ssh.write_all(&b).await.is_err()
            {
                break;
            }
        }
        let _ = to_ssh.shutdown().await;
    });
    tokio::spawn(async move {
        let mut buf = vec![0u8; 65536];
        while let Ok(n) = from_ssh.read(&mut buf).await {
            if n == 0 || sink.send(Message::Binary(buf[..n].to_vec().into())).await.is_err() {
                break;
            }
        }
    });
    let (r, w) = tokio::io::split(ours);
    let mut rd = PacketReader::new(r);
    let mut wr = PacketWriter::new(w);
    let e = |e: ssh::SshError| e.to_string();
    let v_c = b"SSH-chisel-v3-client";
    wr.write_raw(b"SSH-chisel-v3-client\r\n").await.map_err(e)?;
    let v_s = rd.read_ident().await.map_err(e)?;
    let i_c = ssh::kexinit(&["curve25519-sha256", "kex-strict-c-v00@openssh.com"], "ssh-ed25519");
    wr.write(&i_c).await.map_err(e)?;
    let i_s = rd.read().await.map_err(e)?;
    let secret = [42u8; 32];
    let q_c = x25519_dalek::x25519(secret, x25519_dalek::X25519_BASEPOINT_BYTES);
    let mut init = vec![ssh::KEX_ECDH_INIT];
    put_str(&mut init, &q_c);
    wr.write(&init).await.map_err(e)?;
    let reply = rd.read().await.map_err(e)?;
    let mut r = Rd(&reply[1..]);
    let k_s = r.bytes().map_err(e)?.to_vec();
    let q_s: [u8; 32] = r.bytes().map_err(e)?.try_into().map_err(|_| "Q_S")?;
    let sig = r.bytes().map_err(e)?.to_vec();
    let got = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(&k_s));
    if got != fingerprint {
        return Err(format!("fingerprint {got} != {fingerprint}"));
    }
    let k = x25519_dalek::x25519(secret, q_s);
    let h = ssh::exchange_hash(v_c, v_s.as_bytes(), &i_c, &i_s, &k_s, &q_c, &q_s, &k);
    // Host key signature over H.
    let mut kr = Rd(&k_s);
    kr.bytes().map_err(e)?;
    let pk: [u8; 32] = kr.bytes().map_err(e)?.try_into().map_err(|_| "key")?;
    let mut sr = Rd(&sig);
    sr.bytes().map_err(e)?;
    let sig: [u8; 64] = sr.bytes().map_err(e)?.try_into().map_err(|_| "sig")?;
    ed25519_dalek::VerifyingKey::from_bytes(&pk)
        .map_err(|e| e.to_string())?
        .verify_strict(&h, &ed25519_dalek::Signature::from_bytes(&sig))
        .map_err(|e| e.to_string())?;
    let cipher = ssh::agree(&i_c).map_err(e)?.cipher_in;
    let len = if cipher.starts_with("aes256") { 32 } else { 16 };
    if rd.read().await.map_err(e)? != [21] {
        return Err("expected NEWKEYS".into());
    }
    rd.set_keys(
        ssh::Keys::new(&cipher, &ssh::derive(&k, &h, b'D', &h, len), &ssh::derive(&k, &h, b'B', &h, 12)).map_err(e)?,
    );
    wr.write(&[21]).await.map_err(e)?;
    wr.set_keys(
        ssh::Keys::new(&cipher, &ssh::derive(&k, &h, b'C', &h, len), &ssh::derive(&k, &h, b'A', &h, 12)).map_err(e)?,
    );
    let mut m = vec![5];
    put_str(&mut m, b"ssh-userauth");
    wr.write(&m).await.map_err(e)?;
    if rd.read().await.map_err(e)?.first() != Some(&6) {
        return Err("service refused".into());
    }
    let (user, pass) = credentials.split_once(':').ok_or("credentials")?;
    let mut m = vec![50];
    put_str(&mut m, user.as_bytes());
    put_str(&mut m, b"ssh-connection");
    put_str(&mut m, b"password");
    m.push(0);
    put_str(&mut m, pass.as_bytes());
    wr.write(&m).await.map_err(e)?;
    if rd.read().await.map_err(e)?.first() != Some(&52) {
        return Err("authentication failed".into());
    }
    let config = json!({"Version": "test", "Remotes": [{
        "LocalHost": "0.0.0.0", "LocalPort": local_port.to_string(), "LocalProto": "tcp",
        "RemoteHost": "127.0.0.1", "RemotePort": agent_port.to_string(), "RemoteProto": "tcp",
        "Socks": false, "Reverse": true, "Stdio": false}]});
    let mut m = vec![80];
    put_str(&mut m, b"config");
    m.push(1);
    m.extend_from_slice(config.to_string().as_bytes());
    wr.write(&m).await.map_err(e)?;
    let ok = rd.read().await.map_err(e)?;
    if ok.first() != Some(&81) {
        return Err(format!("config refused: {}", String::from_utf8_lossy(&ok[1..])));
    }
    // Channels: one writer task, one reader loop, one task per dialled connection.
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Vec<u8>>();
    tokio::spawn(async move {
        while let Some(p) = out_rx.recv().await {
            if wr.write(&p).await.is_err() {
                break;
            }
        }
    });
    let conns: Arc<Mutex<HashMap<u32, tokio::net::tcp::OwnedWriteHalf>>> = Default::default();
    let mut next = 100u32;
    loop {
        let p = match rd.read().await {
            Ok(p) => p,
            Err(_) => return Ok(()),
        };
        let mut r = Rd(&p[1..]);
        match p[0] {
            90 => {
                assert_eq!(r.str().map_err(e)?, "chisel");
                let theirs = r.u32().map_err(e)?;
                r.u32().map_err(e)?;
                r.u32().map_err(e)?;
                let addr = String::from_utf8(r.rest().to_vec()).map_err(|_| "addr")?;
                let ours = next;
                next += 1;
                let tcp = tokio::net::TcpStream::connect(&addr).await.map_err(|e| e.to_string())?;
                let (mut tr, tw) = tcp.into_split();
                conns.lock().await.insert(ours, tw);
                let mut c = vec![91];
                for v in [theirs, ours, 8 << 20, 32768] {
                    put_u32(&mut c, v);
                }
                out_tx.send(c).map_err(|_| "closed")?;
                let tx = out_tx.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 16384];
                    while let Ok(n) = tr.read(&mut buf).await {
                        if n == 0 {
                            break;
                        }
                        let mut d = vec![94];
                        put_u32(&mut d, theirs);
                        put_str(&mut d, &buf[..n]);
                        let _ = tx.send(d);
                    }
                    let mut d = vec![96];
                    put_u32(&mut d, theirs);
                    let _ = tx.send(d);
                });
            }
            94 => {
                let ours = r.u32().map_err(e)?;
                let data = r.bytes().map_err(e)?.to_vec();
                if let Some(w) = conns.lock().await.get_mut(&ours) {
                    let _ = w.write_all(&data).await;
                }
            }
            96 => {
                let ours = r.u32().map_err(e)?;
                if let Some(w) = conns.lock().await.get_mut(&ours) {
                    let _ = w.shutdown().await;
                }
            }
            _ => {}
        }
    }
}

/// Fails the test with `what` instead of hanging.
async fn within<T>(what: &str, f: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(30), f).await.unwrap_or_else(|_| panic!("timed out: {what}"))
}

#[tokio::test]
async fn edge_environment_through_the_tunnel() {
    let tmp = tempfile::tempdir().unwrap();
    let pw = tmp.path().join("pw");
    std::fs::write(&pw, "admin-password-123").unwrap();
    let tunnel_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tunnel_port = tunnel_listener.local_addr().unwrap().port();
    let config = Config::parse_from([
        "container-crane",
        "--data",
        tmp.path().join("data").to_str().unwrap(),
        "--admin-password-file",
        pw.to_str().unwrap(),
        "--tunnel-addr",
        &format!("127.0.0.1:{tunnel_port}"),
        "--edge-checkin-interval",
        "1",
    ]);
    let state = AppState::open(config).await.unwrap();
    let (_stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    tokio::spawn(super::serve(state.tunnels().clone(), tunnel_listener, stop_rx));
    let app = crate::api::router(state.clone());
    let (_, _, jwt) =
        call(&app, "POST", "/api/auth", &[], Some(json!({"Username": "admin", "Password": "admin-password-123"})))
            .await;
    let bearer = format!("Bearer {}", jwt["jwt"].as_str().unwrap());
    let admin = [("Authorization", bearer.as_str())];
    let agent_port = fake_agent_api(state.agent_public_key()).await;

    let (s, _, env) = call(
        &app,
        "POST",
        "/api/crane/environments",
        &admin,
        Some(json!({"name": "edge", "kind": "docker_edge_agent", "url": "http://127.0.0.1:9000"})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{env}");
    let id = env["id"].as_i64().unwrap();
    let key = crane_docker::edge::EdgeKey::decode(env["edge"]["edge_key"].as_str().unwrap()).unwrap();
    assert_eq!(key.server_url, "http://127.0.0.1:9000");
    assert_eq!(key.tunnel_addr, format!("127.0.0.1:{tunnel_port}"));
    assert_eq!(key.environment_id, id);
    assert_eq!(key.fingerprint, state.tunnels().fingerprint());
    assert_eq!(env["edge"]["tunnel"], "IDLE");

    // Not associated yet: down, no heartbeat.
    let (_, _, ep) = call(&app, "GET", &format!("/api/endpoints/{id}"), &admin, None).await;
    assert_eq!(
        (ep["Type"].as_i64(), ep["Status"].as_i64(), ep["Heartbeat"].as_bool()),
        (Some(4), Some(2), Some(false))
    );

    // First poll associates the edge ID.
    let status = format!("/api/endpoints/{id}/edge/status");
    let agent =
        [("X-PortainerAgent-EdgeID", "edge-1"), ("Portainer-Agent-Platform", "1"), ("Portainer-Agent", "2.27.9")];
    let (s, h, poll) = call(&app, "GET", &status, &agent, None).await;
    assert_eq!(s, StatusCode::OK, "{poll}");
    assert_eq!((poll["status"].as_str(), poll["checkin"].as_f64()), (Some("IDLE"), Some(1.0)));
    let port = poll["port"].as_u64().unwrap() as u16;
    assert!(h.contains_key("etag"));
    let (s, _, _) = call(&app, "GET", &status, &[("X-PortainerAgent-EdgeID", "intruder")], None).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _, _) = call(&app, "GET", &status, &[], None).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (_, _, ep) = call(&app, "GET", &format!("/api/endpoints/{id}"), &admin, None).await;
    assert_eq!(
        (ep["EdgeID"].as_str(), ep["Status"].as_i64(), ep["Heartbeat"].as_bool()),
        (Some("edge-1"), Some(1), Some(true))
    );

    // A Docker call asks for the tunnel; the agent sees REQUIRED and opens it.
    let app2 = app.clone();
    let bearer2 = bearer.clone();
    let pending = tokio::spawn(async move {
        call(&app2, "GET", &format!("/api/endpoints/{id}/docker/info"), &[("Authorization", bearer2.as_str())], None)
            .await
    });
    let mut creds = String::new();
    for _ in 0..100 {
        let (_, _, p) = call(&app, "GET", &status, &agent, None).await;
        if p["status"] == "REQUIRED" {
            creds = crane_docker::edge::open_credentials(p["credentials"].as_str().unwrap(), "edge-1").unwrap();
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(creds.starts_with(&format!("crane-edge-{id}:")), "no REQUIRED status");
    let url = format!("ws://127.0.0.1:{tunnel_port}/");
    // Wrong password: refused.
    let wrong = format!("crane-edge-{id}:wrong");
    assert!(within("wrong password", tunnel_client(&url, &key.fingerprint, &wrong, port, agent_port)).await.is_err());
    // Wrong remote port: configuration refused.
    let err = within("wrong remote", tunnel_client(&url, &key.fingerprint, &creds, port.wrapping_add(1), agent_port))
        .await
        .unwrap_err();
    assert!(err.contains("config refused"), "{err}");
    let fp = key.fingerprint.clone();
    let client = tokio::spawn(async move { tunnel_client(&url, &fp, &creds, port, agent_port).await });
    let (s, _, info) = tokio::time::timeout(Duration::from_secs(20), pending).await.unwrap().unwrap();
    assert_eq!(s, StatusCode::OK, "{info}");
    assert_eq!(info["Name"], "behind-edge");
    let (_, h, p) = call(&app, "GET", &status, &agent, None).await;
    assert_eq!(p["status"], "ACTIVE");
    // An unchanged answer is not sent again.
    let etag = h["etag"].to_str().unwrap().to_owned();
    let (s, h, _) = call(&app, "GET", &status, &[agent[0], ("If-None-Match", &format!("x, {etag}"))], None).await;
    assert_eq!(s, StatusCode::NOT_MODIFIED);
    assert_eq!(h["etag"].to_str().unwrap(), etag);
    // Bigger than one window, and several at once.
    let mut set = tokio::task::JoinSet::new();
    for _ in 0..3 {
        let (app, bearer) = (app.clone(), bearer.clone());
        set.spawn(async move {
            call(&app, "GET", &format!("/api/endpoints/{id}/docker/big"), &[("Authorization", bearer.as_str())], None)
                .await
        });
    }
    while let Some(r) = within("big responses", set.join_next()).await {
        let (s, _, big) = r.unwrap();
        assert_eq!(s, StatusCode::OK);
        assert_eq!(big["data"].as_str().map(str::len), Some(5 * 1024 * 1024));
    }
    let (_, _, list) = within("list", call(&app, "GET", "/api/crane/environments", &admin, None)).await;
    let e = list.as_array().unwrap().iter().find(|e| e["id"] == id).unwrap().clone();
    assert_eq!((e["edge"]["tunnel"].as_str(), e["edge"]["agent_version"].as_str()), (Some("ACTIVE"), Some("2.27.9")));

    // Deleting the environment drops its tunnel.
    let (s, _, _) =
        within("delete", call(&app, "DELETE", &format!("/api/crane/environments/{id}"), &admin, None)).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let done = tokio::time::timeout(Duration::from_secs(10), client).await.unwrap().unwrap();
    assert!(done.is_ok(), "{done:?}");
}
