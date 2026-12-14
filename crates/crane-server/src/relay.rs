//! Local engine relay: a unix socket that forwards Docker API requests to an engine
//! reached through our own client (signed and certificate-pinned for agents). Lets the
//! `docker` CLI (compose) work against environments it cannot reach by itself.
//!
//! The socket lives in a private temporary directory (0700; short path, since unix
//! socket paths are limited to ~108 bytes) for the duration of one operation.
//! Upgrades (attach, BuildKit sessions) are not relayed: compose `up -d`, `stop` and
//! `down` do not need them.

use std::path::PathBuf;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use crane_docker::engine::{EngineAddr, EngineClient};

#[derive(Clone)]
struct Target {
    client: EngineClient<Body>,
    addr: EngineAddr,
}

async fn relay(State(t): State<Target>, req: Request) -> Response {
    match crane_docker::proxy::forward(&t.client, &t.addr, req).await {
        Ok(res) => res.map(Body::new).into_response(),
        Err(crane_docker::proxy::ProxyError::BadPath) => StatusCode::BAD_REQUEST.into_response(),
        Err(crane_docker::proxy::ProxyError::Unreachable(e)) => (StatusCode::BAD_GATEWAY, e).into_response(),
    }
}

/// A running relay; stops and removes its socket when dropped.
#[derive(Debug)]
pub struct Relay {
    dir: PathBuf,
    task: tokio::task::JoinHandle<()>,
}

impl Relay {
    /// Starts a relay in a new private temporary directory.
    pub async fn start(client: EngineClient<Body>, addr: EngineAddr) -> std::io::Result<Self> {
        let id = uuid::Uuid::new_v4().simple().to_string();
        let dir = std::env::temp_dir().join(format!("crane-relay-{}", &id[..12]));
        let mut b = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            b.mode(0o700);
        }
        b.create(&dir)?; // fails if it exists: never reuse someone else's directory
        let listener = tokio::net::UnixListener::bind(dir.join("docker.sock"))?;
        let app = axum::Router::new().fallback(relay).with_state(Target { client, addr });
        let task = tokio::spawn(async move {
            if let Err(e) = axum::serve(listener, app).await {
                tracing::warn!(error = %e, "engine relay stopped");
            }
        });
        Ok(Self { dir, task })
    }

    /// The address to give the `docker` CLI.
    pub fn addr(&self) -> EngineAddr {
        EngineAddr::Unix(self.dir.join("docker.sock"))
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.task.abort();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}
