//! Edge tunnel server (ADR 0010): edge agents open an SSH-over-websocket reverse
//! tunnel (the chisel protocol) to `--tunnel-addr`, and the server reaches each
//! agent's API through it.
//!
//! Per edge environment the [`Tunnels`] registry keeps a loopback listener
//! (`127.0.0.1:<port>`, the port also named in the agent's reverse remote). The engine
//! client connects there like to any agent; each accepted connection asks for the
//! tunnel (status `REQUIRED` at the next poll), waits for the agent to open it, then
//! rides on a fresh SSH channel to the agent's API. A tunnel without traffic for
//! `--edge-tunnel-idle` seconds is closed (status back to `IDLE`).

#[cfg(test)]
mod e2e;
pub mod ssh;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::watch;

use ssh::{ChanEvent, HostKey, Remote, SessionHandle};

/// Websocket subprotocol of the tunnel client.
pub const PROTOCOL: &str = "chisel-v3";
/// User name prefix of the tunnel credentials (`<prefix><environment id>`).
const USER_PREFIX: &str = "crane-edge-";
/// After `REQUIRED` was reported for two poll intervals plus this margin without a
/// tunnel, one `IDLE` is reported: an agent whose tunnel client gave up (it does not
/// retry) still believes its tunnel open and only drops it on `IDLE`.
const REQUIRED_MARGIN: Duration = Duration::from_secs(5);

/// Tunnel state reported in a poll answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PollTunnel {
    pub status: &'static str,
    pub port: u16,
    /// `user:password`, only while `REQUIRED`.
    pub credentials: Option<String>,
}

struct EnvTunnel {
    port: u16,
    listener: Option<tokio::task::JoinHandle<()>>,
    session: Option<(SessionHandle, String)>,
    ready: Option<watch::Sender<Option<SessionHandle>>>,
    credentials: Option<(String, String)>,
    wanted_since: Option<Instant>,
    reset_pending: bool,
    last_activity: Option<Instant>,
    last_check_in: Option<u64>,
    agent_version: Option<String>,
}

impl Default for EnvTunnel {
    /// An agent seen for the first time by this process may still believe in a tunnel
    /// to a previous run: start with an `IDLE` to make it drop it.
    fn default() -> Self {
        Self {
            port: 0,
            listener: None,
            session: None,
            ready: None,
            credentials: None,
            wanted_since: None,
            reset_pending: true,
            last_activity: None,
            last_check_in: None,
            agent_version: None,
        }
    }
}

impl EnvTunnel {
    fn ready_tx(&mut self) -> &watch::Sender<Option<SessionHandle>> {
        self.ready.get_or_insert_with(|| watch::channel(None).0)
    }
}

struct Inner {
    envs: Mutex<HashMap<i64, EnvTunnel>>,
    host_key: Arc<HostKey>,
    idle: Duration,
}

/// Edge tunnels of every environment.
#[derive(Clone)]
pub struct Tunnels(Arc<Inner>);

impl std::fmt::Debug for Tunnels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tunnels").field("host_key", &self.0.host_key).finish_non_exhaustive()
    }
}

fn random_password() -> String {
    let mut b = [0u8; 24];
    let _ = getrandom::fill(&mut b);
    b.iter().map(|v| format!("{v:02x}")).collect()
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

impl Tunnels {
    pub fn new(host_key: HostKey, idle: Duration) -> Self {
        Self(Arc::new(Inner { envs: Mutex::new(HashMap::new()), host_key: Arc::new(host_key), idle }))
    }

    fn envs(&self) -> std::sync::MutexGuard<'_, HashMap<i64, EnvTunnel>> {
        self.0.envs.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Fingerprint the agents pin (part of the edge key).
    pub fn fingerprint(&self) -> String {
        self.0.host_key.fingerprint()
    }

    /// Records a poll; returns the tunnel state to report.
    pub fn poll(&self, env: i64, now_unix: u64, agent_version: Option<String>, checkin: Duration) -> PollTunnel {
        let mut envs = self.envs();
        let t = envs.entry(env).or_default();
        t.last_check_in = Some(now_unix);
        if agent_version.is_some() {
            t.agent_version = agent_version;
        }
        let status = if t.session.is_some() {
            ssh_status::ACTIVE
        } else if let Some(since) = t.wanted_since {
            if t.reset_pending || since.elapsed() > checkin * 2 + REQUIRED_MARGIN {
                t.reset_pending = false;
                t.wanted_since = Some(Instant::now());
                ssh_status::IDLE
            } else {
                ssh_status::REQUIRED
            }
        } else {
            t.reset_pending = false;
            ssh_status::IDLE
        };
        let credentials = (status == ssh_status::REQUIRED).then(|| {
            let (u, p) = t.credentials.get_or_insert_with(|| (format!("{USER_PREFIX}{env}"), random_password()));
            format!("{u}:{p}")
        });
        PollTunnel { status, port: t.port, credentials }
    }

    /// Unix time of the agent's last poll (since this process started).
    pub fn last_check_in(&self, env: i64) -> Option<u64> {
        self.envs().get(&env).and_then(|t| t.last_check_in)
    }

    pub fn agent_version(&self, env: i64) -> Option<String> {
        self.envs().get(&env).and_then(|t| t.agent_version.clone())
    }

    /// Whether the tunnel is up.
    pub fn is_active(&self, env: i64) -> bool {
        self.envs().get(&env).is_some_and(|t| t.session.is_some())
    }

    /// Status as the poll would report it (without changing anything).
    pub fn status(&self, env: i64) -> &'static str {
        match self.envs().get(&env) {
            Some(t) if t.session.is_some() => ssh_status::ACTIVE,
            Some(t) if t.wanted_since.is_some() => ssh_status::REQUIRED,
            _ => ssh_status::IDLE,
        }
    }

    /// Loopback port of an environment's tunnel (its listener starts on first use).
    pub async fn local_port(&self, env: i64, wait: Duration) -> std::io::Result<u16> {
        if let Some(p) = self.envs().get(&env).map(|t| t.port).filter(|p| *p != 0) {
            return Ok(p);
        }
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let mut envs = self.envs();
        let t = envs.entry(env).or_default();
        if t.port != 0 {
            return Ok(t.port);
        }
        t.port = port;
        let me = self.clone();
        t.listener = Some(tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else { continue };
                let me = me.clone();
                tokio::spawn(async move { me.carry(env, tcp, wait).await });
            }
        }));
        Ok(port)
    }

    /// Waits for the tunnel (asking for it), then carries one local connection over a
    /// new channel.
    async fn carry(&self, env: i64, tcp: tokio::net::TcpStream, wait: Duration) {
        let mut rx = {
            let mut envs = self.envs();
            let t = envs.entry(env).or_default();
            t.last_activity = Some(Instant::now());
            if t.session.is_none() && t.wanted_since.is_none() {
                t.wanted_since = Some(Instant::now());
            }
            t.ready_tx().subscribe()
        };
        let handle = match tokio::time::timeout(wait, rx.wait_for(Option::is_some)).await {
            Ok(Ok(h)) => h.clone(),
            _ => {
                tracing::debug!(environment = env, "edge tunnel not opened in time");
                return;
            }
        };
        let Some(handle) = handle else { return };
        let target = self.envs().get(&env).and_then(|t| t.session.as_ref().map(|s| s.1.clone())).unwrap_or_default();
        if let Err(e) = bridge(&handle, &target, tcp, || self.touch(env)).await {
            tracing::debug!(environment = env, error = %e, "edge tunnel channel failed");
        }
    }

    /// Records tunnel traffic (idle closing counts from the last byte, not from open
    /// connections: the engine client keeps idle ones pooled).
    fn touch(&self, env: i64) {
        if let Some(t) = self.envs().get_mut(&env) {
            t.last_activity = Some(Instant::now());
        }
    }

    /// Closes tunnels idle for longer than the configured time.
    pub async fn close_idle(&self) {
        let idle: Vec<SessionHandle> = self
            .envs()
            .values()
            .filter(|t| t.last_activity.is_none_or(|a| a.elapsed() > self.0.idle))
            .filter_map(|t| t.session.as_ref().map(|s| s.0.clone()))
            .collect();
        for h in idle {
            tracing::info!(session = h.id, "closing idle edge tunnel");
            h.disconnect().await;
        }
    }

    /// Drops everything about an environment (deleted).
    pub fn forget(&self, env: i64) {
        let Some(t) = self.envs().remove(&env) else { return };
        if let Some(l) = t.listener {
            l.abort();
        }
        if let Some((h, _)) = t.session {
            h.disconnect_now();
        }
    }

    pub fn host_key(&self) -> Arc<HostKey> {
        self.0.host_key.clone()
    }
}

/// Re-exported for the poll handler.
pub mod ssh_status {
    pub use crane_compat::edge::tunnel_status::{ACTIVE, IDLE, REQUIRED};
}

impl ssh::Hooks for Tunnels {
    fn authenticate(&self, user: &str, password: &str) -> Option<i64> {
        let env: i64 = user.strip_prefix(USER_PREFIX)?.parse().ok()?;
        let envs = self.envs();
        let (u, p) = envs.get(&env)?.credentials.as_ref()?;
        (constant_time_eq(u.as_bytes(), user.as_bytes()) && constant_time_eq(p.as_bytes(), password.as_bytes()))
            .then_some(env)
    }

    fn configure(&self, env: i64, remotes: &[Remote]) -> Result<String, String> {
        let port = self.envs().get(&env).map(|t| t.port).unwrap_or(0);
        match remotes {
            [r] if r.reverse && r.local_port == port.to_string() && !r.remote_port.is_empty() => {
                let host = if r.remote_host.is_empty() { "127.0.0.1" } else { r.remote_host.as_str() };
                Ok(format!("{host}:{}", r.remote_port))
            }
            _ => Err(format!("only one reverse remote on port {port} is allowed")),
        }
    }

    fn ready(&self, env: i64, handle: SessionHandle) {
        let mut envs = self.envs();
        let t = envs.entry(env).or_default();
        let target = String::new();
        t.wanted_since = None;
        t.last_activity = Some(Instant::now());
        t.session = Some((handle.clone(), target));
        t.ready_tx().send_replace(Some(handle));
        tracing::info!(environment = env, "edge tunnel open");
    }

    fn closed(&self, env: i64, session: u64) {
        let mut envs = self.envs();
        let Some(t) = envs.get_mut(&env) else { return };
        if t.session.as_ref().is_some_and(|s| s.0.id == session) {
            t.session = None;
            t.credentials = None;
            t.reset_pending = true;
            t.ready_tx().send_replace(None);
            tracing::info!(environment = env, "edge tunnel closed");
        }
    }
}

/// Carries one TCP connection over a new channel until either side ends.
async fn bridge(
    handle: &SessionHandle,
    target: &str,
    tcp: tokio::net::TcpStream,
    touch: impl Fn(),
) -> Result<(), String> {
    let mut ch = handle.open(target).await?;
    let id = ch.id;
    let (mut rd, mut wr) = tcp.into_split();
    let max = (ch.max_packet as usize).min(32 * 1024);
    let window = ch.window.clone();
    let up = async {
        let mut buf = vec![0u8; max];
        loop {
            let n = match rd.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            touch();
            match window.acquire_many(n as u32).await {
                Ok(p) => p.forget(),
                Err(_) => return,
            }
            if !handle.send(id, axum::body::Bytes::copy_from_slice(&buf[..n])).await {
                return;
            }
        }
        handle.eof(id).await;
    };
    let down = async {
        while let Some(ev) = ch.events.recv().await {
            match ev {
                ChanEvent::Data(d) => {
                    touch();
                    if wr.write_all(&d).await.is_err() {
                        break;
                    }
                    handle.consumed(id, d.len() as u32).await;
                }
                ChanEvent::Eof => {
                    let _ = wr.shutdown().await;
                }
            }
        }
    };
    tokio::pin!(up, down);
    tokio::select! {
        _ = &mut up => down.await,
        _ = &mut down => {}
    }
    handle.close(id).await;
    Ok(())
}

// ---------------------------------------------------------------- listener

async fn upgrade(
    State(t): State<Tunnels>,
    headers: HeaderMap,
    ws: Result<WebSocketUpgrade, axum::extract::ws::rejection::WebSocketUpgradeRejection>,
) -> Response {
    let protocol_ok = headers
        .get("sec-websocket-protocol")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|p| p.trim() == PROTOCOL));
    match ws {
        Ok(ws) if protocol_ok => ws
            .protocols([PROTOCOL])
            .on_upgrade(move |socket| async move {
                if let Err(e) = run_session(t, socket).await {
                    tracing::debug!(error = %e, "edge tunnel session ended");
                }
            })
            .into_response(),
        _ => (StatusCode::NOT_FOUND, "Not found").into_response(),
    }
}

/// Byte stream over websocket binary messages, then one SSH session on it.
async fn run_session(t: Tunnels, socket: WebSocket) -> Result<(), ssh::SshError> {
    use futures_util::{SinkExt, StreamExt};
    let (ours, theirs) = tokio::io::duplex(256 * 1024);
    let (mut sink, mut stream) = socket.split();
    let (mut from_ws, mut to_ws) = tokio::io::split(theirs);
    let inbound = async move {
        while let Some(Ok(m)) = stream.next().await {
            match m {
                Message::Binary(b) => {
                    if to_ws.write_all(&b).await.is_err() {
                        break;
                    }
                }
                Message::Text(s) => {
                    if to_ws.write_all(s.as_bytes()).await.is_err() {
                        break;
                    }
                }
                Message::Close(_) => break,
                _ => {}
            }
        }
        let _ = to_ws.shutdown().await;
    };
    let outbound = async move {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match from_ws.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if sink.send(Message::Binary(axum::body::Bytes::copy_from_slice(&buf[..n]))).await.is_err() {
                        break;
                    }
                }
            }
        }
        let _ = sink.close().await;
    };
    let pump = tokio::spawn(async move {
        tokio::join!(inbound, outbound);
    });
    let (r, w) = tokio::io::split(ours);
    let host = t.host_key();
    let res = ssh::serve(r, w, host, Arc::new(t)).await;
    // The session's end closes our side of the pipe: let the last bytes (a refusal,
    // a disconnect) reach the client and the websocket close, then give up.
    let abort = pump.abort_handle();
    if tokio::time::timeout(Duration::from_secs(5), pump).await.is_err() {
        abort.abort();
    }
    res
}

/// The tunnel listener's routes: the websocket upgrade on any path, plus `/health`.
pub fn router(t: Tunnels) -> axum::Router {
    axum::Router::new().route("/health", axum::routing::get(|| async { "OK\n" })).fallback(upgrade).with_state(t)
}

/// Serves the tunnel listener and closes idle tunnels until `shutdown` fires.
pub async fn serve(
    t: Tunnels,
    listener: tokio::net::TcpListener,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) -> std::io::Result<()> {
    let idle = t.clone();
    let reaper = tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(10));
        loop {
            tick.tick().await;
            idle.close_idle().await;
        }
    });
    let app = router(t).into_make_service_with_connect_info::<SocketAddr>();
    let res = axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let _ = shutdown.wait_for(|v| *v).await;
        })
        .await;
    reaper.abort();
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use ssh::Hooks as _;

    fn tunnels() -> Tunnels {
        Tunnels::new(HostKey::from_seed([4; 32]), Duration::from_secs(300))
    }

    #[tokio::test]
    async fn poll_states_and_credentials() {
        let t = tunnels();
        let port = t.local_port(3, Duration::from_millis(50)).await.unwrap();
        let every = Duration::from_secs(5);
        let p = t.poll(3, 100, Some("2.27.9".into()), every);
        assert_eq!((p.status, p.port, p.credentials.as_deref()), ("IDLE", port, None));
        assert_eq!(t.last_check_in(3), Some(100));
        assert_eq!(t.agent_version(3).as_deref(), Some("2.27.9"));
        // A local connection asks for the tunnel.
        let c = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        let p = t.poll(3, 105, None, every);
        assert_eq!(p.status, "REQUIRED");
        let creds = p.credentials.unwrap();
        let (user, pass) = creds.split_once(':').unwrap();
        assert_eq!(user, "crane-edge-3");
        // Credentials stay the same while required.
        assert_eq!(t.poll(3, 110, None, every).credentials.unwrap(), creds);
        assert_eq!(t.authenticate(user, pass), Some(3));
        assert_eq!(t.authenticate(user, "nope"), None);
        assert_eq!(t.authenticate("crane-edge-4", pass), None);
        let remote = |port: u16| Remote {
            local_host: "0.0.0.0".into(),
            local_port: port.to_string(),
            remote_host: "10.0.0.5".into(),
            remote_port: "9001".into(),
            reverse: true,
        };
        assert_eq!(t.configure(3, &[remote(port)]).unwrap(), "10.0.0.5:9001");
        assert!(t.configure(3, &[remote(port + 1)]).is_err());
        assert!(t.configure(3, &[remote(port), remote(port)]).is_err());
        drop(c);
    }
}
