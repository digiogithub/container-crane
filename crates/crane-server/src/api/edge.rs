//! Edge agents (ADR 0010): the poll endpoint and the calls an agent makes next, all
//! authenticated by the agent's edge ID (`X-PortainerAgent-EdgeID`) instead of a user.
//! The edge ID is fixed when the environment is created (a random UUID unless the
//! administrator gives one); a call with any other ID is refused with the same 403 as
//! every other failure, so nothing can claim an environment by polling first.

use crate::tunnel::constant_time_eq;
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

/// Every refused edge call gets this same answer (unknown environment, not an edge
/// one, missing or wrong edge ID), so a caller learns nothing from the difference.
pub(super) fn refused() -> ApiError {
    ApiError::forbidden("Invalid Edge identifier")
}

/// The edge ID of a new environment: the given one when it is a UUID, else a random one.
fn pinned_edge_id(given: Option<&str>) -> ApiResult<String> {
    match given.map(str::trim).filter(|g| !g.is_empty()) {
        Some(g) if g.len() == 36 && uuid::Uuid::try_parse(g).is_ok() => Ok(g.to_owned()),
        Some(_) => Err(ApiError::bad_request("The edge ID must be a UUID")),
        None => Ok(uuid::Uuid::new_v4().to_string()),
    }
}

/// Edge settings of a new environment: the edge ID its agent must present, the URL
/// agents poll and the tunnel address written into the edge key. `server_url`
/// defaults to `--public-url`; the tunnel address to the host of that URL with the
/// tunnel listener's port.
pub(crate) fn edge_config(
    state: &AppState,
    server_url: &str,
    tunnel_addr: Option<&str>,
    checkin: Option<u64>,
    edge_id: Option<&str>,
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
    config.insert("edge_id".into(), pinned_edge_id(edge_id)?.into());
    config.insert("edge_server_url".into(), server.clone().into());
    config.insert("edge_tunnel_addr".into(), tunnel.into());
    if let Some(c) = checkin.filter(|c| *c > 0) {
        config.insert("edge_checkin_interval".into(), c.min(3600).into());
    }
    Ok((server, config))
}

pub(super) fn checkin_of(state: &AppState, config: &serde_json::Value) -> u64 {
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

/// Edge fields of the compatible environment view. The edge ID is a credential: only
/// administrators (`show_id`) get it.
pub(crate) fn compat_fields(
    state: &AppState,
    env: &Environment,
    config: &serde_json::Value,
    show_id: bool,
) -> EdgeFields {
    if !env.kind.is_edge() {
        return EdgeFields::default();
    }
    let checkin = checkin_of(state, config);
    EdgeFields {
        edge_id: if show_id { config["edge_id"].as_str().unwrap_or_default().to_owned() } else { String::new() },
        edge_key: edge_key(state, env, config),
        edge_checkin_interval: checkin as i64,
        last_check_in_date: state.tunnels().last_check_in(env.id).unwrap_or(0) as i64,
        heartbeat: heartbeat(state, env.id, checkin),
        edge: if config["edge_async"] == true {
            crane_compat::endpoints::EdgeSettings {
                async_mode: true,
                ping_interval: checkin as i64,
                snapshot_interval: state.config().edge_async_snapshot_interval as i64,
                command_interval: checkin as i64,
            }
        } else {
            Default::default()
        },
        is_edge: true,
    }
}

/// Edge state in the native API.
#[derive(Debug, Clone, Serialize)]
pub struct EdgeView {
    pub edge_key: String,
    /// The edge ID the agent must be started with (administrators only: it is the
    /// agent's credential).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edge_id: Option<String>,
    /// Whether the agent has polled at least once.
    pub associated: bool,
    pub checkin_interval: u64,
    /// Unix time of the last poll seen by this process.
    pub last_check_in: Option<u64>,
    pub heartbeat: bool,
    /// `IDLE`, `REQUIRED` or `ACTIVE` (always `IDLE` in async mode).
    pub tunnel: &'static str,
    /// The agent pushes snapshots and fetches commands instead of opening a tunnel.
    pub async_mode: bool,
    pub agent_version: Option<String>,
    pub server_url: String,
    pub tunnel_addr: String,
}

pub(crate) fn view(state: &AppState, env: &Environment, config: &serde_json::Value, show_id: bool) -> Option<EdgeView> {
    env.kind.is_edge().then(|| {
        let checkin = checkin_of(state, config);
        EdgeView {
            edge_key: edge_key(state, env, config),
            edge_id: config["edge_id"].as_str().filter(|_| show_id).map(str::to_owned),
            associated: config.get("edge_associated_at").is_some(),
            checkin_interval: checkin,
            last_check_in: state.tunnels().last_check_in(env.id),
            heartbeat: heartbeat(state, env.id, checkin),
            tunnel: state.tunnels().status(env.id),
            async_mode: config["edge_async"] == true,
            agent_version: state
                .tunnels()
                .agent_version(env.id)
                .or_else(|| config["agent_version"].as_str().map(str::to_owned)),
            server_url: config["edge_server_url"].as_str().unwrap_or(&env.url).to_owned(),
            tunnel_addr: config["edge_tunnel_addr"].as_str().unwrap_or_default().to_owned(),
        }
    })
}

pub(super) fn header_str<'a>(h: &'a HeaderMap, k: &str) -> Option<&'a str> {
    h.get(k).and_then(|v| v.to_str().ok()).map(str::trim).filter(|v| !v.is_empty())
}

/// The environment an edge call is about, checking the caller's edge ID.
pub(super) async fn edge_env(
    state: &AppState,
    id: i64,
    headers: &HeaderMap,
) -> ApiResult<(Environment, serde_json::Value, String)> {
    let given = header_str(headers, HEADER_EDGE_ID).ok_or_else(refused)?;
    let env = state.store().environment(id).await.ok().filter(|e| e.kind.is_edge()).ok_or_else(refused)?;
    let config = state.store().environment_config(id).await.map_err(|_| refused())?;
    let pinned = config["edge_id"].as_str().ok_or_else(refused)?;
    if !constant_time_eq(pinned.as_bytes(), given.as_bytes()) {
        return Err(refused());
    }
    Ok((env, config, given.to_owned()))
}

/// `GET /api/endpoints/{id}/edge/status`: the agent's poll.
/// `PUT /api/endpoints/{id}/association` (administrators): de-associates the edge agent.
/// The edge ID is rotated to a new random UUID and the association, agent version and
/// tunnel are dropped, so the current agent is refused from now on; an agent started
/// with the new ID (the environment's agent command shows it) takes over. The reference
/// lets the next agent to poll claim the environment instead; pinned edge IDs (ADR
/// 0010) rule that out.
pub async fn disassociate(
    State(state): State<AppState>,
    auth: crate::api::auth::Auth,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    auth.require_admin()?;
    if !state.store().environment(id).await?.kind.is_edge() {
        return Err(ApiError::bad_request("Not an edge environment"));
    }
    let mut patch = serde_json::Map::new();
    patch.insert("edge_id".into(), uuid::Uuid::new_v4().to_string().into());
    patch.insert("edge_associated_at".into(), serde_json::Value::Null);
    patch.insert("agent_version".into(), serde_json::Value::Null);
    patch.insert("edge_async".into(), serde_json::Value::Null);
    state.store().merge_environment_config(id, &patch).await?;
    state.store().clear_edge_async(id).await?;
    state.tunnels().forget(id);
    state.forget_engine(id);
    tracing::info!(env = id, "edge agent de-associated; edge ID rotated");
    Ok(StatusCode::NO_CONTENT)
}

/// Records what a valid poll says about the agent: first association, version,
/// platform and mode (`async_mode`). Returns whether this was its first poll and the
/// version it gave.
pub(super) async fn record_agent(
    state: &AppState,
    env: &mut Environment,
    config: &serde_json::Value,
    headers: &HeaderMap,
    async_mode: bool,
) -> ApiResult<(bool, Option<String>)> {
    let id = env.id;
    let version = header_str(headers, HEADER_EDGE_VERSION).map(|v| v.chars().take(64).collect::<String>());
    // The agent says which platform it runs on.
    let kind = match header_str(headers, HEADER_EDGE_PLATFORM) {
        Some("2") => EnvironmentKind::KubernetesEdgeAgent,
        Some("1" | "3") => EnvironmentKind::DockerEdgeAgent,
        _ => env.kind,
    };
    let first = config.get("edge_associated_at").is_none();
    let mut patch = serde_json::Map::new();
    if first {
        patch.insert("edge_associated_at".into(), now_unix().into());
    }
    if let Some(v) = &version
        && config["agent_version"].as_str() != Some(v.as_str())
    {
        patch.insert("agent_version".into(), v.clone().into());
    }
    if (config["edge_async"] == true) != async_mode {
        patch.insert("edge_async".into(), async_mode.into());
    }
    if !patch.is_empty() {
        state.store().merge_environment_config(id, &patch).await?;
    }
    let kind_changed = kind != env.kind;
    if kind_changed {
        state.store().set_environment_kind(id, kind).await?;
        env.kind = kind;
    }
    if kind_changed || patch.contains_key("edge_async") {
        state.forget_engine(id);
    }
    if first {
        tracing::info!(environment = id, kind = ?kind, async_mode, "edge agent polled for the first time");
    }
    Ok((first, version))
}

pub async fn status(State(state): State<AppState>, Path(id): Path<i64>, headers: HeaderMap) -> ApiResult<Response> {
    let (mut env, config, edge_id) = edge_env(&state, id, &headers).await?;
    let edge_id = edge_id.as_str();
    let (first, version) = record_agent(&state, &mut env, &config, &headers, false).await?;
    if first {
        // First snapshot through the tunnel, so the environment shows its contents.
        let st = state.clone();
        let e = env.clone();
        tokio::spawn(async move {
            crate::jobs::snapshot_environment_with(&st, &e, true).await;
        });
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
        return Err(refused());
    }
    Err(ApiError::not_found("Edge stacks, jobs and configurations are not supported"))
}

/// `POST /api/endpoints/global-key` (auto-onboarding with a global key): not supported.
pub async fn unsupported_mode() -> ApiError {
    ApiError::bad_request("Edge auto-onboarding is not supported; create the environment and use its edge key")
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
        let (url, c) = edge_config(&s, "http://10.1.2.3:9000/", None, Some(7), None).unwrap();
        assert_eq!(url, "http://10.1.2.3:9000");
        assert!(uuid::Uuid::try_parse(c["edge_id"].as_str().unwrap()).is_ok(), "random UUID");
        assert_eq!(c["edge_tunnel_addr"], "10.1.2.3:8123");
        assert_eq!(c["edge_checkin_interval"], 7);
        let id = "0b8e3f2a-6c1d-4e5f-9a7b-8c9d0e1f2a3b";
        let (_, c) = edge_config(&s, "https://crane.example", Some("tunnel.example:443"), None, Some(id)).unwrap();
        assert_eq!(c["edge_tunnel_addr"], "tunnel.example:443");
        assert_eq!(c["edge_id"], id);
        assert!(edge_config(&s, "https://crane.example", None, None, Some("my-agent")).is_err(), "not a UUID");
        assert!(edge_config(&s, "ftp://x", None, None, None).is_err());
        assert!(edge_config(&s, "", None, None, None).is_err(), "no --public-url");
        assert!(edge_config(&s, "http://x", Some("nohost"), None, None).is_err());
    }
}
