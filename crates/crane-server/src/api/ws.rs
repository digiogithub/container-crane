//! Websocket bridges for interactive streams (ADR 0005).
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
use crane_core::model::{Environment, EnvironmentKind};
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

async fn authorize_exec(state: &AppState, auth: &Auth, env: &Environment) -> ApiResult<()> {
    let bindings = state.store().role_bindings_for(auth.user.id, &auth.principal.teams).await?;
    let acc = effective_access(&auth.principal, Target { environment: env.id, group: env.group_id }, &bindings);
    if !acc.allows(Permission::Exec) {
        return Err(ApiError::forbidden("Missing permission resource.exec"));
    }
    Ok(())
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
    if env.kind != EnvironmentKind::Docker {
        return Err(ApiError::bad_request("Not a Docker environment"));
    }
    authorize_exec(&state, &auth, &env).await?;

    // Start the exec with a hijacked connection before accepting the websocket, so
    // engine errors surface as HTTP errors.
    let (client, addr) = state.engine(&env).map_err(|e| ApiError::bad_request(e.to_string()))?;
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
    let stream = TokioIo::new(upgraded);
    let exec_id = q.id.clone();
    let st = state.clone();
    Ok(ws.on_upgrade(move |socket| bridge(socket, stream, st, env, exec_id)))
}

#[derive(Debug, Deserialize)]
struct Control {
    #[serde(rename = "type")]
    kind: String,
    cols: u16,
    rows: u16,
}

async fn resize(state: &AppState, env: &Environment, exec_id: &str, cols: u16, rows: u16) {
    let Ok((client, addr)) = state.engine(env) else { return };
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

async fn bridge<S>(socket: WebSocket, stream: S, state: AppState, env: Environment, exec_id: String)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let (mut ws_tx, mut ws_rx) = socket.split();
    let (mut rd, mut wr) = tokio::io::split(stream);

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
                        resize(&state, &env, &exec_id, c.cols, c.rows).await;
                        continue;
                    }
                    t.as_str().as_bytes().to_vec()
                }
                Message::Binary(b) => b.to_vec(),
                Message::Close(_) => break,
                _ => continue,
            };
            if wr.write_all(&data).await.is_err() {
                break;
            }
        }
        let _ = wr.shutdown().await;
    };
    tokio::select! { _ = to_client => {}, _ = from_client => {} }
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
