//! Websocket bridges for interactive streams (ADR 0005).
//!
//! `GET /api/websocket/pod` does the same for a Kubernetes pod container, and
//! `GET /api/websocket/kubernetes-shell?endpointId=` for a kubectl shell pod started
//! for the caller (see `crane_kube::shell`).
//!
//! `GET /api/websocket/exec?endpointId=<env>&id=<execId>` upgrades to a websocket and
//! bridges it to `POST /exec/{id}/start` on the engine (hijacked TCP stream), the same
//! contract as the reference product: the client first creates the exec instance
//! through the Docker proxy (`POST /containers/{id}/exec` with `Tty: true`).
//!
//! Frames: binary or text from the client are written to the process stdin; process
//! output is sent as binary frames. A text frame `{"type":"resize","cols":N,"rows":M}`
//! resizes the TTY instead of being written to stdin.

use axum::body::Body;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::{Request, StatusCode, header};
use axum::response::Response;
use crane_core::model::Environment;
use crane_core::rbac::{Permission, Target, effective_access};
use futures_util::{SinkExt, StreamExt};
use hyper_util::rt::TokioIo;
use serde::Deserialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::auth::Auth;
use super::error::{ApiError, ApiResult};
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct ExecQuery {
    #[serde(rename = "endpointId")]
    endpoint_id: i64,
    id: String,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.chars().all(|c| c.is_ascii_alphanumeric())
}

/// Exec permission, plus ownership of the target for ownership-restricted roles.
async fn authorize_exec(state: &AppState, auth: &Auth, env: &Environment, target: ExecTarget<'_>) -> ApiResult<()> {
    let bindings = state.store().role_bindings_for(auth.user.id, &auth.principal.teams).await?;
    let acc = effective_access(&auth.principal, Target { environment: env.id, group: env.group_id }, &bindings);
    if !acc.allows(Permission::Exec) {
        return Err(ApiError::forbidden("Missing permission resource.exec"));
    }
    if acc.ownership_restricted && !acc.admin {
        let (client, addr) = state.engine(env).await.map_err(|e| ApiError::bad_request(e.to_string()))?;
        let viewer = super::ownership::Viewer::load(state, auth, env).await?;
        match target {
            ExecTarget::Exec(id) => super::ownership::check_exec(&viewer, &client, &addr, id).await?,
            ExecTarget::Container(id) => {
                super::ownership::check_item(&viewer, &client, &addr, crane_core::ownership::kind::CONTAINER, id)
                    .await?;
            }
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum ExecTarget<'a> {
    Exec(&'a str),
    Container(&'a str),
}

/// `GET /api/websocket/exec`.
pub async fn exec(
    State(state): State<AppState>,
    auth: Auth,
    Query(q): Query<ExecQuery>,
    ws: WebSocketUpgrade,
) -> ApiResult<Response> {
    if !valid_id(&q.id) {
        return Err(ApiError::bad_request("Invalid exec id"));
    }
    let env = state.store().environment(q.endpoint_id).await?;
    if !env.kind.is_docker() {
        return Err(ApiError::bad_request("Not a Docker environment"));
    }
    authorize_exec(&state, &auth, &env, ExecTarget::Exec(&q.id)).await?;

    // Start the exec with a hijacked connection before accepting the websocket, so
    // engine errors surface as HTTP errors.
    let (client, addr) = state.engine(&env).await.map_err(|e| ApiError::bad_request(e.to_string()))?;
    let req = Request::post(format!("{}/exec/{}/start", addr.base(), q.id))
        .header(header::HOST, "docker")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CONNECTION, "Upgrade")
        .header(header::UPGRADE, "tcp")
        .body(Body::from(r#"{"Detach":false,"Tty":true}"#))
        .map_err(ApiError::internal)?;
    let res = client
        .request(req)
        .await
        .map_err(|e| ApiError::new(StatusCode::BAD_GATEWAY, "Unable to reach the Docker environment", e.to_string()))?;
    if res.status() != StatusCode::SWITCHING_PROTOCOLS && !res.status().is_success() {
        return Err(ApiError::new(StatusCode::BAD_GATEWAY, "Exec start failed", res.status().to_string()));
    }
    let upgraded = hyper::upgrade::on(res)
        .await
        .map_err(|e| ApiError::new(StatusCode::BAD_GATEWAY, "Exec stream not available", e.to_string()))?;
    let (rd, wr) = tokio::io::split(TokioIo::new(upgraded));
    let exec_id = q.id.clone();
    Ok(ws.on_upgrade(move |socket| {
        bridge(socket, rd, wr, move |c, r| {
            let (state, env, exec_id) = (state.clone(), env.clone(), exec_id.clone());
            async move { resize(&state, &env, &exec_id, c, r).await }
        })
    }))
}

/// Container id or name (`[A-Za-z0-9][A-Za-z0-9_.-]*`).
fn valid_container(id: &str) -> bool {
    id.len() <= 128
        && id.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// `GET /api/websocket/attach?endpointId=&id=<container>`: attaches to a running
/// container's main process (stdin, stdout, stderr; raw stream as the engine sends it).
pub async fn attach(
    State(state): State<AppState>,
    auth: Auth,
    Query(q): Query<ExecQuery>,
    ws: WebSocketUpgrade,
) -> ApiResult<Response> {
    if !valid_container(&q.id) {
        return Err(ApiError::bad_request("Invalid container id"));
    }
    let env = state.store().environment(q.endpoint_id).await?;
    if !env.kind.is_docker() {
        return Err(ApiError::bad_request("Not a Docker environment"));
    }
    authorize_exec(&state, &auth, &env, ExecTarget::Container(&q.id)).await?;
    let (client, addr) = state.engine(&env).await.map_err(|e| ApiError::bad_request(e.to_string()))?;
    let req = Request::post(format!("{}/containers/{}/attach?stream=1&stdin=1&stdout=1&stderr=1", addr.base(), q.id))
        .header(header::HOST, "docker")
        .header(header::CONNECTION, "Upgrade")
        .header(header::UPGRADE, "tcp")
        .body(Body::empty())
        .map_err(ApiError::internal)?;
    let res = client
        .request(req)
        .await
        .map_err(|e| ApiError::new(StatusCode::BAD_GATEWAY, "Unable to reach the Docker environment", e.to_string()))?;
    match res.status() {
        StatusCode::SWITCHING_PROTOCOLS | StatusCode::OK => {}
        StatusCode::NOT_FOUND => return Err(ApiError::not_found("No such container")),
        s => return Err(ApiError::new(StatusCode::BAD_GATEWAY, "Attach failed", s.to_string())),
    }
    let upgraded = hyper::upgrade::on(res)
        .await
        .map_err(|e| ApiError::new(StatusCode::BAD_GATEWAY, "Attach stream not available", e.to_string()))?;
    let (rd, wr) = tokio::io::split(TokioIo::new(upgraded));
    let id = q.id.clone();
    Ok(ws.on_upgrade(move |socket| {
        bridge(socket, rd, wr, move |cols, rows| {
            let (state, env, id) = (state.clone(), env.clone(), id.clone());
            async move {
                let Ok((client, addr)) = state.engine(&env).await else { return };
                let Ok(req) = Request::post(format!("{}/containers/{id}/resize?h={rows}&w={cols}", addr.base()))
                    .header(header::HOST, "docker")
                    .body(Body::empty())
                else {
                    return;
                };
                if let Err(e) = client.request(req).await {
                    tracing::debug!(error = %e, "attach resize failed");
                }
            }
        })
    }))
}

#[cfg(test)]
#[test]
fn container_ids() {
    assert!(valid_container("web_1.x-y"));
    assert!(valid_container("abc123"));
    assert!(!valid_container("-x"));
    assert!(!valid_container("a/b"));
    assert!(!valid_container("a?b"));
    assert!(!valid_container(""));
}

#[derive(Debug, Deserialize)]
struct Control {
    #[serde(rename = "type")]
    kind: String,
    cols: u16,
    rows: u16,
}

async fn resize(state: &AppState, env: &Environment, exec_id: &str, cols: u16, rows: u16) {
    let Ok((client, addr)) = state.engine(env).await else { return };
    let Ok(req) = Request::post(format!("{}/exec/{exec_id}/resize?h={rows}&w={cols}", addr.base()))
        .header(header::HOST, "docker")
        .body(Body::empty())
    else {
        return;
    };
    if let Err(e) = client.request(req).await {
        tracing::debug!(error = %e, "exec resize failed");
    }
}

/// Pumps bytes between the websocket and a process: binary/text frames to `wr`, `rd` to
/// binary frames; resize control frames go to `on_resize`.
async fn bridge<R, W, F, Fut>(socket: WebSocket, mut rd: R, mut wr: W, on_resize: F)
where
    R: tokio::io::AsyncRead + Unpin + Send,
    W: tokio::io::AsyncWrite + Unpin + Send,
    F: Fn(u16, u16) -> Fut + Send,
    Fut: std::future::Future<Output = ()> + Send,
{
    let (mut ws_tx, mut ws_rx) = socket.split();

    let to_client = async move {
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            match rd.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if ws_tx.send(Message::Binary(buf[..n].to_vec().into())).await.is_err() {
                        break;
                    }
                }
            }
        }
        let _ = ws_tx.send(Message::Close(None)).await;
    };
    let from_client = async move {
        while let Some(Ok(msg)) = ws_rx.next().await {
            let data: Vec<u8> = match msg {
                Message::Text(t) => {
                    if let Ok(c) = serde_json::from_str::<Control>(t.as_str())
                        && c.kind == "resize"
                    {
                        on_resize(c.cols, c.rows).await;
                        continue;
                    }
                    t.as_str().as_bytes().to_vec()
                }
                Message::Binary(b) => b.to_vec(),
                Message::Close(_) => break,
                _ => continue,
            };
            if wr.write_all(&data).await.is_err() || wr.flush().await.is_err() {
                break;
            }
        }
        let _ = wr.shutdown().await;
    };
    tokio::select! { _ = to_client => {}, _ = from_client => {} }
}

#[derive(Debug, Deserialize)]
pub struct PodQuery {
    #[serde(rename = "endpointId")]
    endpoint_id: i64,
    namespace: String,
    #[serde(rename = "podName")]
    pod_name: String,
    #[serde(rename = "containerName")]
    container_name: Option<String>,
    command: Option<String>,
}

/// `GET /api/websocket/pod?endpointId=&namespace=&podName=&containerName=&command=`.
/// `command` is a single program (default `sh`); arguments are not accepted, as in the
/// reference product.
pub async fn pod(
    State(state): State<AppState>,
    auth: Auth,
    Query(q): Query<PodQuery>,
    ws: WebSocketUpgrade,
) -> ApiResult<Response> {
    let env = state.store().environment(q.endpoint_id).await?;
    if !env.kind.is_kubernetes() {
        return Err(ApiError::bad_request("Not a Kubernetes environment"));
    }
    let acc = {
        let b = state.store().role_bindings_for(auth.user.id, &auth.principal.teams).await?;
        effective_access(&auth.principal, Target { environment: env.id, group: env.group_id }, &b)
    };
    if !acc.allows(Permission::Exec) {
        return Err(ApiError::forbidden("Missing permission resource.exec"));
    }
    if !acc.admin && acc.namespace_restricted && q.namespace != "default" {
        let allowed = state.store().namespaces_for(env.id, auth.user.id, &auth.principal.teams).await?;
        if !allowed.contains(&q.namespace) {
            return Err(ApiError::forbidden(format!("No access to namespace {}", q.namespace)));
        }
    }
    let command = q.command.unwrap_or_else(|| "sh".into());
    if command.is_empty() || !command.chars().all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c)) {
        return Err(ApiError::bad_request("Invalid command"));
    }
    let client = state.kube_client(&env).await.map_err(|e| {
        ApiError::new(StatusCode::BAD_GATEWAY, "Unable to reach the Kubernetes environment", e.to_string())
    })?;
    let mut exec = crane_kube::exec::PodExec::start(
        client,
        &q.namespace,
        &q.pod_name,
        q.container_name.as_deref().filter(|c| !c.is_empty()),
        vec![command],
    )
    .await
    .map_err(|e| match e {
        crane_kube::exec::ExecError::Invalid(what) => ApiError::bad_request(format!("Invalid {what}")),
        crane_kube::exec::ExecError::Kube(d) => ApiError::new(StatusCode::BAD_GATEWAY, "Exec failed", d),
    })?;
    let Some((stdin, stdout)) = exec.io() else {
        exec.abort();
        return Err(ApiError::new(StatusCode::BAD_GATEWAY, "Exec stream not available", ""));
    };
    let resizer = exec.resizer();
    Ok(ws.on_upgrade(move |socket| async move {
        bridge(socket, stdout, stdin, move |c, r| {
            let resizer = resizer.clone();
            async move { resizer.resize(c, r).await }
        })
        .await;
        exec.abort();
    }))
}

#[derive(Debug, Deserialize)]
pub struct ShellQuery {
    #[serde(rename = "endpointId")]
    endpoint_id: i64,
}

/// Lifetime of one kubectl shell session.
const SHELL_LIFETIME: std::time::Duration = std::time::Duration::from_secs(3600);

pub async fn kubectl_shell(
    State(state): State<AppState>,
    auth: Auth,
    Query(q): Query<ShellQuery>,
    ws: WebSocketUpgrade,
) -> ApiResult<Response> {
    let env = state.store().environment(q.endpoint_id).await?;
    if !env.kind.is_kubernetes() {
        return Err(ApiError::bad_request("Not a Kubernetes environment"));
    }
    let acc = {
        let b = state.store().role_bindings_for(auth.user.id, &auth.principal.teams).await?;
        effective_access(&auth.principal, Target { environment: env.id, group: env.group_id }, &b)
    };
    let namespaces = if acc.admin || !acc.namespace_restricted {
        Default::default()
    } else {
        state.store().namespaces_for(env.id, auth.user.id, &auth.principal.teams).await?
    };
    let client = state.kube_client(&env).await.map_err(|e| {
        ApiError::new(StatusCode::BAD_GATEWAY, "Unable to reach the Kubernetes environment", e.to_string())
    })?;
    let Ok(grant) = crane_kube::shell::grant(&acc, &namespaces) else {
        if let Err(e) = crane_kube::shell::revoke(&client, auth.user.id).await {
            tracing::warn!(env = env.id, user = auth.user.id, error = %e, "revoking kubectl shell bindings failed");
        }
        return Err(ApiError::forbidden("No Kubernetes access in this environment"));
    };
    let spec = crane_kube::shell::ShellSpec {
        namespace: state.config().kubectl_shell_namespace.clone(),
        user_id: auth.user.id,
        image: state.config().kubectl_shell_image.clone(),
        grant,
        lifetime: SHELL_LIFETIME,
    };
    let suffix = uuid::Uuid::new_v4().simple().to_string()[..8].to_owned();
    let pod = crane_kube::shell::start(&client, &spec, &suffix).await.map_err(|e| {
        tracing::warn!(env = env.id, user = auth.user.id, error = %e, "kubectl shell failed to start");
        ApiError::new(StatusCode::BAD_GATEWAY, "Unable to start the kubectl shell", e.to_string())
    })?;
    let ns = spec.namespace.clone();
    let started = crane_kube::exec::PodExec::start(client.clone(), &ns, &pod, Some("shell"), vec!["sh".into()]).await;
    let mut exec = match started {
        Ok(e) => e,
        Err(e) => {
            crane_kube::shell::stop(&client, &ns, &pod).await;
            return Err(ApiError::new(StatusCode::BAD_GATEWAY, "Exec failed", e.to_string()));
        }
    };
    let Some((stdin, stdout)) = exec.io() else {
        exec.abort();
        crane_kube::shell::stop(&client, &ns, &pod).await;
        return Err(ApiError::new(StatusCode::BAD_GATEWAY, "Exec stream not available", ""));
    };
    let resizer = exec.resizer();
    tracing::info!(env = env.id, user = auth.user.id, %pod, "kubectl shell started");
    Ok(ws.on_upgrade(move |socket| async move {
        let session = bridge(socket, stdout, stdin, move |c, r| {
            let resizer = resizer.clone();
            async move { resizer.resize(c, r).await }
        });
        // The pod ends itself after its lifetime; close the socket then too.
        let _ = tokio::time::timeout(SHELL_LIFETIME, session).await;
        exec.abort();
        crane_kube::shell::stop(&client, &ns, &pod).await;
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_ids_are_validated() {
        assert!(valid_id("3f2a9c"));
        assert!(!valid_id(""));
        assert!(!valid_id("../x"));
        assert!(!valid_id("a b"));
    }
}
