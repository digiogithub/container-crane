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

/// Ways a test client breaks the protocol once a channel is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Misbehave {
    /// Sends more data than the window the server granted.
    Flood,
    /// Grows the server's window past 2^32 - 1.
    WindowOverflow,
}

/// Minimal tunnel client: websocket, SSH handshake (client side), password login,
/// `config`, then serves the channels the server opens by dialling their address.
async fn tunnel_client(
    url: &str,
    fingerprint: &str,
    credentials: &str,
    local_port: u16,
    agent_port: u16,
    misbehave: Option<Misbehave>,
) -> Result<(), String> {
    let mut req = url.into_client_request().unwrap();
    req.headers_mut().insert("sec-websocket-protocol", super::PROTOCOL.parse().unwrap());
    // The previous test connection may still hold the per-address slot for a moment.
    let mut tries = 0;
    let ws = loop {
        match tokio_tungstenite::connect_async(req.clone()).await {
            Ok((ws, _)) => break ws,
            Err(e) if tries >= 20 => return Err(format!("connect: {e}")),
            Err(_) => {
                tries += 1;
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    };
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
        // The client gave up: hang up instead of leaving the server waiting.
        let _ = sink.close().await;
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
                if misbehave == Some(Misbehave::WindowOverflow) {
                    for _ in 0..2 {
                        let mut d = vec![93];
                        put_u32(&mut d, theirs);
                        put_u32(&mut d, u32::MAX);
                        let _ = out_tx.send(d);
                    }
                }
                if misbehave == Some(Misbehave::Flood) {
                    // Ignore the window the server granted (2 MiB): it must hang up.
                    for _ in 0..70 {
                        let mut d = vec![94];
                        put_u32(&mut d, theirs);
                        put_str(&mut d, &[0u8; 32 * 1024]);
                        let _ = out_tx.send(d);
                    }
                }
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
        // One connection per address until its tunnel is open: the open tunnel must
        // give its slot back for the later attempts below to get through.
        "--tunnel-max-per-ip",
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
    assert_eq!((env["edge"]["tunnel"].as_str(), env["edge"]["associated"].as_bool()), (Some("IDLE"), Some(false)));
    // The server picks the edge ID (a UUID) unless the administrator gives one.
    let edge_id = env["edge"]["edge_id"].as_str().unwrap().to_owned();
    assert!(uuid::Uuid::try_parse(&edge_id).is_ok(), "{env}");
    let edge_id = edge_id.as_str();
    let mine = json!({"name": "e2", "kind": "docker_edge_agent", "url": "http://127.0.0.1:9000",
        "edge_id": "0b8e3f2a-6c1d-4e5f-9a7b-8c9d0e1f2a3b"});
    let (s, _, e2) = call(&app, "POST", "/api/crane/environments", &admin, Some(mine)).await;
    assert_eq!(
        (s, e2["edge"]["edge_id"].as_str()),
        (StatusCode::CREATED, Some("0b8e3f2a-6c1d-4e5f-9a7b-8c9d0e1f2a3b"))
    );
    let bad = json!({"name": "e3", "kind": "docker_edge_agent", "url": "http://127.0.0.1:9000", "edge_id": "edge-1"});
    assert_eq!(call(&app, "POST", "/api/crane/environments", &admin, Some(bad)).await.0, StatusCode::BAD_REQUEST);

    // Not polled yet: down, no heartbeat.
    let (_, _, ep) = call(&app, "GET", &format!("/api/endpoints/{id}"), &admin, None).await;
    assert_eq!(
        (ep["Type"].as_i64(), ep["Status"].as_i64(), ep["Heartbeat"].as_bool()),
        (Some(4), Some(2), Some(false))
    );

    // Any other edge ID (or none) is refused, even before the agent first polls, and
    // does not claim the environment.
    let status = format!("/api/endpoints/{id}/edge/status");
    for h in [vec![("X-PortainerAgent-EdgeID", "intruder"), ("Portainer-Agent-Platform", "2")], vec![]] {
        let (s, _, body) = call(&app, "GET", &status, &h, None).await;
        assert_eq!(
            (s, body.clone()),
            (StatusCode::FORBIDDEN, json!({"message": "Access denied", "details": "Invalid Edge identifier"}))
        );
    }
    let (s, _, body) =
        call(&app, "GET", "/api/endpoints/999/edge/status", &[("X-PortainerAgent-EdgeID", edge_id)], None).await;
    assert_eq!(
        (s, body.clone()),
        (StatusCode::FORBIDDEN, json!({"message": "Access denied", "details": "Invalid Edge identifier"}))
    );
    let (_, _, list) = call(&app, "GET", "/api/crane/environments", &admin, None).await;
    let e = list.as_array().unwrap().iter().find(|e| e["id"] == id).unwrap().clone();
    assert_eq!((e["kind"].as_str(), e["edge"]["associated"].as_bool()), (Some("docker_edge_agent"), Some(false)));

    // The pinned edge ID works.
    let agent =
        [("X-PortainerAgent-EdgeID", edge_id), ("Portainer-Agent-Platform", "1"), ("Portainer-Agent", "2.27.9")];
    let (s, h, poll) = call(&app, "GET", &status, &agent, None).await;
    assert_eq!(s, StatusCode::OK, "{poll}");
    assert_eq!((poll["status"].as_str(), poll["checkin"].as_f64()), (Some("IDLE"), Some(1.0)));
    let port = poll["port"].as_u64().unwrap() as u16;
    assert!(h.contains_key("etag"));
    let (_, _, ep) = call(&app, "GET", &format!("/api/endpoints/{id}"), &admin, None).await;
    assert_eq!(
        (ep["EdgeID"].as_str(), ep["Status"].as_i64(), ep["Heartbeat"].as_bool()),
        (Some(edge_id), Some(1), Some(true))
    );

    // Users who are not administrators never see the edge ID.
    let (_, _, user) = call(
        &app,
        "POST",
        "/api/users",
        &admin,
        Some(json!({"Username": "viewer", "Password": "viewer-password-1", "Role": 2})),
    )
    .await;
    let uid = user["Id"].as_i64().unwrap().to_string();
    let grant = json!({"UserAccessPolicies": {uid: {"RoleId": 0}}});
    let (s, _, _) = call(&app, "PUT", &format!("/api/endpoints/{id}"), &admin, Some(grant)).await;
    assert_eq!(s, StatusCode::OK);
    let (_, _, jwt) =
        call(&app, "POST", "/api/auth", &[], Some(json!({"Username": "viewer", "Password": "viewer-password-1"})))
            .await;
    let viewer_bearer = format!("Bearer {}", jwt["jwt"].as_str().unwrap());
    let viewer = [("Authorization", viewer_bearer.as_str())];
    let (s, _, ep) = call(&app, "GET", &format!("/api/endpoints/{id}"), &viewer, None).await;
    assert_eq!((s, ep["EdgeID"].as_str(), ep["Heartbeat"].as_bool()), (StatusCode::OK, Some(""), Some(true)));
    let (_, _, list) = call(&app, "GET", "/api/endpoints", &viewer, None).await;
    assert!(list.as_array().unwrap().iter().all(|e| e["EdgeID"] == ""), "{list}");
    let (_, _, list) = call(&app, "GET", "/api/crane/environments", &viewer, None).await;
    let e = list.as_array().unwrap().iter().find(|e| e["id"] == id).unwrap().clone();
    assert!(e["edge"].get("edge_id").is_none() && e["edge"]["edge_key"].is_string(), "{e}");

    // A Docker call asks for the tunnel; the agent sees REQUIRED and opens it.
    let app2 = app.clone();
    let bearer2 = bearer.clone();
    let pending = tokio::spawn(async move {
        call(&app2, "GET", &format!("/api/endpoints/{id}/docker/info"), &[("Authorization", bearer2.as_str())], None)
            .await
    });
    let required = async || {
        for _ in 0..100 {
            let (_, _, p) = call(&app, "GET", &status, &agent, None).await;
            if p["status"] == "REQUIRED" {
                return crane_docker::edge::open_credentials(p["credentials"].as_str().unwrap(), edge_id).unwrap();
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("no REQUIRED status");
    };
    let creds = required().await;
    assert!(creds.starts_with(&format!("crane-edge-{id}:")), "{creds}");
    assert_eq!(required().await, creds, "stable while required");
    let url = format!("ws://127.0.0.1:{tunnel_port}/");
    let fp = key.fingerprint.as_str();
    // Wrong password: refused.
    let wrong = format!("crane-edge-{id}:wrong");
    assert!(within("wrong password", tunnel_client(&url, fp, &wrong, port, agent_port, None)).await.is_err());
    // Wrong remote port: configuration refused.
    let err = within("wrong remote", tunnel_client(&url, fp, &creds, port.wrapping_add(1), agent_port, None))
        .await
        .unwrap_err();
    assert!(err.contains("config refused"), "{err}");
    // That session used the credentials up.
    let err = within("used credentials", tunnel_client(&url, fp, &creds, port, agent_port, None)).await.unwrap_err();
    assert!(err.contains("authentication failed"), "{err}");
    let creds = required().await;
    let client = tokio::spawn({
        let (url, fp, creds) = (url.clone(), fp.to_owned(), creds.clone());
        async move { tunnel_client(&url, &fp, &creds, port, agent_port, None).await }
    });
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

    // Neither the used credentials nor fresh ones open a second tunnel.
    let err = within("reused credentials", tunnel_client(&url, fp, &creds, port, agent_port, None)).await.unwrap_err();
    assert!(err.contains("authentication failed"), "{err}");
    let forged = format!("crane-edge-{id}:forged");
    state.tunnels().envs().get_mut(&id).unwrap().credentials = Some(super::Credentials {
        user: format!("crane-edge-{id}"),
        password: "forged".into(),
        expires: std::time::Instant::now() + Duration::from_secs(60),
    });
    let err = within("second session", tunnel_client(&url, fp, &forged, port, agent_port, None)).await.unwrap_err();
    assert!(err.contains("authentication failed"), "{err}");
    assert!(state.tunnels().is_active(id));

    // A client that ignores the channel window is cut off.
    let session = state.tunnels().envs().get(&id).and_then(|t| t.session.as_ref().map(|s| s.0.clone())).unwrap();
    session.disconnect().await;
    let done = within("first client ends", client).await.unwrap();
    assert!(done.is_ok(), "{done:?}");
    let pending = tokio::spawn({
        let (app, bearer) = (app.clone(), bearer.clone());
        async move {
            call(&app, "GET", &format!("/api/endpoints/{id}/docker/info"), &[("Authorization", bearer.as_str())], None)
                .await
        }
    });
    let creds = required().await;
    let flood =
        within("flooding client", tunnel_client(&url, fp, &creds, port, agent_port, Some(Misbehave::Flood))).await;
    assert!(flood.is_ok(), "{flood:?}");
    let (s, _, _) = within("call over the dropped tunnel", pending).await.unwrap();
    assert_ne!(s, StatusCode::OK);
    assert!(!state.tunnels().is_active(id));

    // So is one that grows the window past 2^32 - 1.
    let pending = tokio::spawn({
        let (app, bearer) = (app.clone(), bearer.clone());
        async move {
            call(&app, "GET", &format!("/api/endpoints/{id}/docker/info"), &[("Authorization", bearer.as_str())], None)
                .await
        }
    });
    let creds = required().await;
    let bad =
        within("window overflow", tunnel_client(&url, fp, &creds, port, agent_port, Some(Misbehave::WindowOverflow)))
            .await;
    assert!(bad.is_ok(), "{bad:?}");
    let (s, _, _) = within("call over the dropped tunnel", pending).await.unwrap();
    assert_ne!(s, StatusCode::OK);
    assert!(!state.tunnels().is_active(id));
    assert_eq!(state.tunnels().status(id), "IDLE");

    // A good client again, for the deletion below.
    let pending = tokio::spawn({
        let (app, bearer) = (app.clone(), bearer.clone());
        async move {
            call(&app, "GET", &format!("/api/endpoints/{id}/docker/info"), &[("Authorization", bearer.as_str())], None)
                .await
        }
    });
    let creds = required().await;
    let client = tokio::spawn({
        let (url, fp) = (url.clone(), fp.to_owned());
        async move { tunnel_client(&url, &fp, &creds, port, agent_port, None).await }
    });
    let (s, _, _) = within("call through the new tunnel", pending).await.unwrap();
    assert_eq!(s, StatusCode::OK);

    // Deleting the environment drops its tunnel.
    let (s, _, _) =
        within("delete", call(&app, "DELETE", &format!("/api/crane/environments/{id}"), &admin, None)).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let done = tokio::time::timeout(Duration::from_secs(10), client).await.unwrap().unwrap();
    assert!(done.is_ok(), "{done:?}");
}

/// A connection that never upgrades, or upgrades and never speaks SSH, is dropped
/// after the handshake time; one address cannot hold more than its share.
#[tokio::test]
async fn stalled_and_excess_tunnel_connections_are_dropped() {
    let tunnels = super::Tunnels::new(
        super::HostKey::from_seed([5; 32]),
        super::Limits { handshake: Duration::from_secs(1), max_per_ip: 2, ..Default::default() },
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (_stop, stop_rx) = tokio::sync::watch::channel(false);
    tokio::spawn(super::serve(tunnels, listener, stop_rx));
    let closed_within = async |c: &mut tokio::net::TcpStream, d: Duration| {
        let mut buf = [0u8; 64];
        let t0 = std::time::Instant::now();
        loop {
            match tokio::time::timeout(d.saturating_sub(t0.elapsed()), c.read(&mut buf)).await {
                Ok(Ok(0) | Err(_)) => return true,
                Ok(Ok(_)) => continue,
                Err(_) => return false,
            }
        }
    };
    let mut a = tokio::net::TcpStream::connect(addr).await.unwrap();
    let mut b = tokio::net::TcpStream::connect(addr).await.unwrap();
    // Third from the same address: closed at once.
    let mut c = tokio::net::TcpStream::connect(addr).await.unwrap();
    assert!(closed_within(&mut c, Duration::from_millis(500)).await, "over the per-address cap");
    assert!(!closed_within(&mut a, Duration::from_millis(200)).await, "within the cap");
    // Silent connections go after the handshake time.
    assert!(closed_within(&mut a, Duration::from_secs(3)).await);
    assert!(closed_within(&mut b, Duration::from_secs(1)).await);
    // A plain answer does not lift the deadline: a keep-alive connection that goes
    // quiet after `/health` is dropped too.
    let mut h = tokio::net::TcpStream::connect(addr).await.unwrap();
    h.write_all(b"GET /health HTTP/1.1\r\nHost: x\r\n\r\n").await.unwrap();
    let mut buf = [0u8; 256];
    let n = h.read(&mut buf).await.unwrap();
    assert!(buf[..n].starts_with(b"HTTP/1.1 200"), "{:?}", String::from_utf8_lossy(&buf[..n]));
    assert!(!closed_within(&mut h, Duration::from_millis(300)).await, "kept alive at first");
    assert!(closed_within(&mut h, Duration::from_secs(2)).await, "dropped at the handshake deadline");
    // Upgraded, then silent: the SSH handshake time runs out.
    let mut req = format!("ws://{addr}/").into_client_request().unwrap();
    req.headers_mut().insert("sec-websocket-protocol", super::PROTOCOL.parse().unwrap());
    let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
    let ended = tokio::time::timeout(Duration::from_secs(4), async {
        while let Some(Ok(m)) = ws.next().await {
            if m.is_close() {
                break;
            }
        }
    })
    .await;
    assert!(ended.is_ok(), "silent SSH client still connected");
}

/// `PUT /api/endpoints/{id}/association`: the edge ID is rotated, so the agent that
/// used the old one is refused and one started with the new ID is accepted.
#[tokio::test]
async fn deassociation_rotates_the_edge_id() {
    let tmp = tempfile::tempdir().unwrap();
    let pw = tmp.path().join("pw");
    std::fs::write(&pw, "admin-password-123").unwrap();
    let config = Config::parse_from([
        "container-crane",
        "--data",
        tmp.path().join("data").to_str().unwrap(),
        "--admin-password-file",
        pw.to_str().unwrap(),
        "--tunnel-disabled",
    ]);
    let state = AppState::open(config).await.unwrap();
    let app = crate::api::router(state.clone());
    let (_, _, jwt) =
        call(&app, "POST", "/api/auth", &[], Some(json!({"Username": "admin", "Password": "admin-password-123"})))
            .await;
    let bearer = format!("Bearer {}", jwt["jwt"].as_str().unwrap());
    let admin = [("Authorization", bearer.as_str())];
    let (_, _, env) = call(
        &app,
        "POST",
        "/api/crane/environments",
        &admin,
        Some(json!({"name": "edge", "kind": "docker_edge_agent", "url": "http://127.0.0.1:9000"})),
    )
    .await;
    let id = env["id"].as_i64().unwrap();
    let old = env["edge"]["edge_id"].as_str().unwrap().to_owned();
    let status = format!("/api/endpoints/{id}/edge/status");
    let poll = |edge_id: String| {
        let (app, status) = (app.clone(), status.clone());
        async move { call(&app, "GET", &status, &[("X-PortainerAgent-EdgeID", edge_id.as_str())], None).await.0 }
    };
    assert_eq!(poll(old.clone()).await, StatusCode::OK);
    let (_, _, e) = call(&app, "GET", &format!("/api/endpoints/{id}"), &admin, None).await;
    assert_eq!(e["EdgeID"], old);
    assert!(e["LastCheckInDate"].as_i64().unwrap_or(0) > 0, "{e}");

    // Only administrators, only edge environments.
    let (_, _, u) = call(
        &app,
        "POST",
        "/api/users",
        &admin,
        Some(json!({"Username": "ops", "Password": "ops-password-123", "Role": 2})),
    )
    .await;
    assert!(u["Id"].is_i64(), "{u}");
    let (_, _, jwt) =
        call(&app, "POST", "/api/auth", &[], Some(json!({"Username": "ops", "Password": "ops-password-123"}))).await;
    let ops_bearer = format!("Bearer {}", jwt["jwt"].as_str().unwrap());
    let ops = [("Authorization", ops_bearer.as_str())];
    let assoc = format!("/api/endpoints/{id}/association");
    assert_eq!(call(&app, "PUT", &assoc, &ops, None).await.0, StatusCode::FORBIDDEN);
    let (_, _, plain) = call(
        &app,
        "POST",
        "/api/crane/environments",
        &admin,
        Some(json!({"name": "plain", "kind": "docker", "url": "tcp://127.0.0.1:1"})),
    )
    .await;
    let plain = format!("/api/endpoints/{}/association", plain["id"]);
    assert_eq!(call(&app, "PUT", &plain, &admin, None).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(call(&app, "PUT", "/api/endpoints/999/association", &admin, None).await.0, StatusCode::NOT_FOUND);

    assert_eq!(call(&app, "PUT", &assoc, &admin, None).await.0, StatusCode::NO_CONTENT);
    let (_, _, e) = call(&app, "GET", &format!("/api/endpoints/{id}"), &admin, None).await;
    let new = e["EdgeID"].as_str().unwrap().to_owned();
    assert!(new != old && uuid::Uuid::try_parse(&new).is_ok(), "{e}");
    assert_eq!(poll(old).await, StatusCode::FORBIDDEN, "the old agent is refused");
    let (_, _, list) = call(&app, "GET", "/api/crane/environments", &admin, None).await;
    let native = list.as_array().unwrap().iter().find(|e| e["id"] == id).unwrap();
    assert_eq!(native["edge"]["associated"], false, "{native}");
    assert_eq!(poll(new).await, StatusCode::OK, "an agent with the new ID takes over");
}
