//! Edge agents (ADR 0010): the poll endpoint and the calls an agent makes next, all
//! authenticated by the agent's edge ID (`X-PortainerAgent-EdgeID`) instead of a user.
//! The first poll with an edge ID associates it with the environment; later polls
//! with another ID are refused.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use crane_compat::edge::PollStatus;
use crane_compat::endpoints::EdgeFields;
use crane_core::model::{Environment, EnvironmentKind};
use crane_docker::edge::{EdgeKey, HEADER_EDGE_ID, HEADER_EDGE_PLATFORM, HEADER_EDGE_VERSION};
use serde::Serialize;

use super::error::{ApiError, ApiResult};
use crate::state::{AppState, now_unix};

/// Edge settings of a new environment: the URL agents poll and the tunnel address
/// written into the edge key. `server_url` defaults to `--public-url`; the tunnel
/// address to the host of that URL with the tunnel listener's port.
pub(crate) fn edge_config(
    state: &AppState,
    server_url: &str,
    tunnel_addr: Option<&str>,
    checkin: Option<u64>,
) -> ApiResult<(String, serde_json::Map<String, serde_json::Value>)> {
    let server = match server_url.trim() {
        "" => state.config().public_url.clone().unwrap_or_default(),
        u => u.to_owned(),
    };
    let server = server.trim_end_matches('/').to_owned();
    let parsed = url::Url::parse(&server)
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some())
        .ok_or_else(|| {
            ApiError::bad_request("URL must be the http(s) address the edge agent uses to reach this server")
        })?;
    let tunnel = match tunnel_addr.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => {
            let t = t.trim_start_matches("tcp://").trim_end_matches('/');
            let ok = t.rsplit_once(':').is_some_and(|(h, p)| !h.is_empty() && p.parse::<u16>().is_ok());
            if !ok || t.contains('|') {
                return Err(ApiError::bad_request("The tunnel address must be host:port"));
            }
            t.to_owned()
        }
        None => {
            let host = parsed.host_str().unwrap_or_default();
            let host = if host.contains(':') && !host.starts_with('[') { format!("[{host}]") } else { host.to_owned() };
            format!("{host}:{}", state.config().tunnel_listen().port())
        }
    };
    if server.contains('|') {
        return Err(ApiError::bad_request("The URL must not contain '|'"));
    }
    let mut config = serde_json::Map::new();
    config.insert("edge_server_url".into(), server.clone().into());
    config.insert("edge_tunnel_addr".into(), tunnel.into());
    if let Some(c) = checkin.filter(|c| *c > 0) {
        config.insert("edge_checkin_interval".into(), c.min(3600).into());
    }
    Ok((server, config))
}

fn checkin_of(state: &AppState, config: &serde_json::Value) -> u64 {
    config["edge_checkin_interval"].as_u64().unwrap_or(state.config().edge_checkin_interval).max(1)
}

/// The key an environment's agent is started with.
pub(crate) fn edge_key(state: &AppState, env: &Environment, config: &serde_json::Value) -> String {
    EdgeKey {
        server_url: config["edge_server_url"].as_str().unwrap_or(&env.url).to_owned(),
        tunnel_addr: config["edge_tunnel_addr"].as_str().unwrap_or_default().to_owned(),
        fingerprint: state.tunnels().fingerprint(),
        environment_id: env.id,
    }
    .encode()
}

/// Whether the agent polled within twice its interval plus 20 seconds.
pub(crate) fn heartbeat(state: &AppState, env: i64, checkin: u64) -> bool {
    state.tunnels().last_check_in(env).is_some_and(|t| now_unix() <= t + 2 * checkin + 20)
}

/// Edge fields of the compatible environment view.
pub(crate) fn compat_fields(state: &AppState, env: &Environment, config: &serde_json::Value) -> EdgeFields {
    if !env.kind.is_edge() {
        return EdgeFields::default();
    }
    let checkin = checkin_of(state, config);
    EdgeFields {
        edge_id: config["edge_id"].as_str().unwrap_or_default().to_owned(),
        edge_key: edge_key(state, env, config),
        edge_checkin_interval: checkin as i64,
        last_check_in_date: state.tunnels().last_check_in(env.id).unwrap_or(0) as i64,
        heartbeat: heartbeat(state, env.id, checkin),
    }
}

/// Edge state in the native API.
#[derive(Debug, Clone, Serialize)]
pub struct EdgeView {
    pub edge_key: String,
    /// Associated agent (`None` until its first poll).
    pub edge_id: Option<String>,
    pub checkin_interval: u64,
    /// Unix time of the last poll seen by this process.
    pub last_check_in: Option<u64>,
    pub heartbeat: bool,
    /// `IDLE`, `REQUIRED` or `ACTIVE`.
    pub tunnel: &'static str,
    pub agent_version: Option<String>,
    pub server_url: String,
    pub tunnel_addr: String,
}

pub(crate) fn view(state: &AppState, env: &Environment, config: &serde_json::Value) -> Option<EdgeView> {
    env.kind.is_edge().then(|| {
        let checkin = checkin_of(state, config);
        EdgeView {
            edge_key: edge_key(state, env, config),
            edge_id: config["edge_id"].as_str().map(str::to_owned),
            checkin_interval: checkin,
            last_check_in: state.tunnels().last_check_in(env.id),
            heartbeat: heartbeat(state, env.id, checkin),
            tunnel: state.tunnels().status(env.id),
            agent_version: state
                .tunnels()
                .agent_version(env.id)
                .or_else(|| config["agent_version"].as_str().map(str::to_owned)),
            server_url: config["edge_server_url"].as_str().unwrap_or(&env.url).to_owned(),
            tunnel_addr: config["edge_tunnel_addr"].as_str().unwrap_or_default().to_owned(),
        }
    })
}

fn header_str<'a>(h: &'a HeaderMap, k: &str) -> Option<&'a str> {
    h.get(k).and_then(|v| v.to_str().ok()).map(str::trim).filter(|v| !v.is_empty())
}

/// The environment an edge call is about, checking the caller's edge ID.
async fn edge_env(state: &AppState, id: i64, headers: &HeaderMap) -> ApiResult<(Environment, serde_json::Value)> {
    let edge_id = header_str(headers, HEADER_EDGE_ID).ok_or_else(|| ApiError::forbidden("Missing Edge identifier"))?;
    // Same answer for unknown and non-edge environments.
    let env = state.store().environment(id).await.ok().filter(|e| e.kind.is_edge());
    let env = env.ok_or_else(|| ApiError::forbidden("Unknown Edge environment"))?;
    let config = state.store().environment_config(id).await?;
    match config["edge_id"].as_str() {
        Some(known) if known == edge_id => Ok((env, config)),
        Some(_) => Err(ApiError::forbidden("Invalid Edge identifier")),
        None => Err(ApiError::forbidden("No Edge agent is associated with this environment yet")),
    }
}

/// `GET /api/endpoints/{id}/edge/status`: the agent's poll.
pub async fn status(State(state): State<AppState>, Path(id): Path<i64>, headers: HeaderMap) -> ApiResult<Response> {
    let edge_id = header_str(&headers, HEADER_EDGE_ID).ok_or_else(|| ApiError::forbidden("Missing Edge identifier"))?;
    let env = state.store().environment(id).await.ok().filter(|e| e.kind.is_edge());
    let mut env = env.ok_or_else(|| ApiError::forbidden("Unknown Edge environment"))?;
    let mut config = state.store().environment_config(id).await?;
    let version = header_str(&headers, HEADER_EDGE_VERSION).map(str::to_owned);
    match config["edge_id"].as_str() {
        Some(known) if known == edge_id => {}
        Some(_) => return Err(ApiError::forbidden("Invalid Edge identifier")),
        None => {
            // First poll: associate this agent; it tells which platform it runs on.
            let kind = match header_str(&headers, HEADER_EDGE_PLATFORM) {
                Some("2") => EnvironmentKind::KubernetesEdgeAgent,
                Some("1" | "3") => EnvironmentKind::DockerEdgeAgent,
                _ => env.kind,
            };
            if !config.is_object() {
                config = serde_json::json!({});
            }
            config["edge_id"] = edge_id.into();
            if let Some(v) = &version {
                config["agent_version"] = v.clone().into();
            }
            state.store().set_environment_config(id, &config).await?;
            if kind != env.kind {
                state.store().set_environment_kind(id, kind).await?;
                env.kind = kind;
            }
            state.forget_engine(id);
            tracing::info!(environment = id, kind = ?kind, "edge agent associated");
            // First snapshot through the tunnel, so the environment shows its contents.
            let st = state.clone();
            let e = env.clone();
            tokio::spawn(async move {
                crate::jobs::snapshot_environment_with(&st, &e, true).await;
            });
        }
    }
    let checkin = checkin_of(&state, &config);
    let wait = std::time::Duration::from_secs((checkin * 3 + 20).min(120));
    state.tunnels().local_port(id, wait).await.map_err(ApiError::internal)?;
    let t = state.tunnels().poll(id, now_unix(), version, std::time::Duration::from_secs(checkin));
    let credentials = match &t.credentials {
        Some(c) => crane_docker::edge::seal_credentials(c, edge_id).map_err(ApiError::internal)?,
        None => String::new(),
    };
    let body = serde_json::to_vec(&PollStatus {
        status: t.status.to_owned(),
        port: t.port,
        schedules: vec![],
        checkin: checkin as f64,
        credentials,
        stacks: vec![],
        edge_configurations: Default::default(),
    })
    .map_err(ApiError::internal)?;
    let tag = crane_docker::edge::etag(&body);
    let given = headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok());
    if crane_docker::edge::if_none_match_hits(given, &tag) {
        return Ok((StatusCode::NOT_MODIFIED, [(header::ETAG, tag)]).into_response());
    }
    Ok((StatusCode::OK, [(header::ETAG, tag), (header::CONTENT_TYPE, "application/json".to_owned())], body)
        .into_response())
}

/// Edge stacks, edge jobs and edge configurations are not offered: the poll lists
/// none, so a well-behaved agent never asks. Answers 404 to an associated agent.
pub async fn nothing_here(
    State(state): State<AppState>,
    Path(params): Path<Vec<(String, String)>>,
    headers: HeaderMap,
) -> ApiResult<StatusCode> {
    let id = params.iter().find(|(k, _)| k == "id").and_then(|(_, v)| v.parse::<i64>().ok());
    if let Some(id) = id {
        edge_env(&state, id, &headers).await?;
    } else if header_str(&headers, HEADER_EDGE_ID).is_none() {
        return Err(ApiError::forbidden("Missing Edge identifier"));
    }
    Err(ApiError::not_found("Edge stacks, jobs and configurations are not supported"))
}

/// `POST /api/endpoints/global-key` (auto-onboarding with a global key) and
/// `POST /api/endpoints/edge/async` (async mode): not supported.
pub async fn unsupported_mode() -> ApiError {
    ApiError::bad_request(
        "Edge auto-onboarding and async mode are not supported; create the environment and use its edge key",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    async fn state() -> (tempfile::TempDir, AppState) {
        let dir = tempfile::tempdir().unwrap();
        let cfg = crate::config::Config::parse_from([
            "container-crane",
            "--data",
            dir.path().to_str().unwrap(),
            "--tunnel-addr",
            "127.0.0.1:8123",
        ]);
        let s = AppState::open(cfg).await.unwrap();
        (dir, s)
    }

    #[tokio::test]
    async fn edge_config_defaults_the_tunnel_to_the_url_host() {
        let (_d, s) = state().await;
        let (url, c) = edge_config(&s, "http://10.1.2.3:9000/", None, Some(7)).unwrap();
        assert_eq!(url, "http://10.1.2.3:9000");
        assert_eq!(c["edge_tunnel_addr"], "10.1.2.3:8123");
        assert_eq!(c["edge_checkin_interval"], 7);
        let (_, c) = edge_config(&s, "https://crane.example", Some("tunnel.example:443"), None).unwrap();
        assert_eq!(c["edge_tunnel_addr"], "tunnel.example:443");
        assert!(edge_config(&s, "ftp://x", None, None).is_err());
        assert!(edge_config(&s, "", None, None).is_err(), "no --public-url");
        assert!(edge_config(&s, "http://x", Some("nohost"), None).is_err());
    }
}
