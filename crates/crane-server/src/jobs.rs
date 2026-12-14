//! Background jobs: environment snapshots (status + summary counts).

use std::time::Duration;

use axum::body::Body;
use crane_core::model::Environment;
use crane_store::Snapshot;
use http_body_util::BodyExt;
use serde_json::{Value, json};

use crate::state::{AppState, now_unix};

/// `GET path` on an environment's engine, parsed as JSON.
pub(crate) async fn docker_get(state: &AppState, env: &Environment, path: &str) -> anyhow::Result<Value> {
    let (client, addr) = state.engine(env).await?;
    let req = axum::http::Request::get(format!("{}{path}", addr.base())).header("host", "docker").body(Body::empty())?;
    let res = tokio::time::timeout(Duration::from_secs(10), client.request(req)).await??;
    anyhow::ensure!(res.status().is_success(), "GET {path}: {}", res.status());
    Ok(serde_json::from_slice(&res.into_body().collect().await?.to_bytes())?)
}

/// Summarises a Docker engine in the compatible snapshot field names.
async fn docker_snapshot(state: &AppState, env: &Environment) -> anyhow::Result<Value> {
    let info = docker_get(state, env, "/info").await?;
    let containers = docker_get(state, env, "/containers/json?all=1").await?;
    let images = docker_get(state, env, "/images/json").await?;
    let volumes = docker_get(state, env, "/volumes").await?;
    let list = containers.as_array().cloned().unwrap_or_default();
    let count = |pred: &dyn Fn(&Value) -> bool| list.iter().filter(|c| pred(c)).count();
    let status = |c: &Value| c["Status"].as_str().unwrap_or("").to_owned();
    Ok(json!({
        "Time": now_unix(),
        "DockerVersion": info["ServerVersion"],
        "Swarm": info["Swarm"]["LocalNodeState"] == "active",
        // A swarm manager reports the swarm's nodes; a standalone engine is one node.
        "NodeCount": info["Swarm"]["Nodes"].as_u64().filter(|n| *n > 0).unwrap_or(1),
        "TotalCPU": info["NCPU"],
        "TotalMemory": info["MemTotal"],
        "ContainerCount": list.len(),
        "RunningContainerCount": count(&|c| c["State"] == "running"),
        "StoppedContainerCount": count(&|c| c["State"] == "exited" || c["State"] == "created" || c["State"] == "dead"),
        "HealthyContainerCount": count(&|c| status(c).contains("(healthy)")),
        "UnhealthyContainerCount": count(&|c| status(c).contains("(unhealthy)")),
        "ImageCount": images.as_array().map(|a| a.len()).unwrap_or(0),
        "VolumeCount": volumes["Volumes"].as_array().map(|a| a.len()).unwrap_or(0),
    }))
}

async fn kube_snapshot(state: &AppState, env: &Environment) -> anyhow::Result<Value> {
    let client = state.kube_client(env).await?;
    let version = tokio::time::timeout(Duration::from_secs(10), client.apiserver_version()).await??;
    let nodes: Value = {
        let req = axum::http::Request::get("/api/v1/nodes").body(Vec::<u8>::new())?;
        tokio::time::timeout(Duration::from_secs(10), client.request::<Value>(req)).await??
    };
    let items = nodes["items"].as_array().cloned().unwrap_or_default();
    Ok(json!({
        "Time": now_unix(),
        "KubernetesVersion": version.git_version,
        "NodeCount": items.len(),
    }))
}

/// Takes one snapshot of one environment and stores it.
pub async fn snapshot_environment(state: &AppState, env: &Environment) -> Snapshot {
    snapshot_environment_with(state, env, false).await
}

/// Like [`snapshot_environment`]; edge environments are only reached when their
/// tunnel is already open or `open_tunnel` asks for it (otherwise their previous
/// snapshot is kept, with the status their agent's heartbeat gives).
pub async fn snapshot_environment_with(state: &AppState, env: &Environment, open_tunnel: bool) -> Snapshot {
    let config = if env.kind.is_edge() {
        state.store().environment_config(env.id).await.unwrap_or_default()
    } else {
        Value::Null
    };
    // Async edge agents push their snapshots; there is nothing to fetch.
    let push = config["edge_async"] == true;
    if env.kind.is_edge() && (push || (!open_tunnel && !state.tunnels().is_active(env.id))) {
        let checkin = config["edge_checkin_interval"].as_u64().unwrap_or(state.config().edge_checkin_interval);
        let alive = crate::api::edge_heartbeat(state, env.id, checkin);
        let previous =
            state.store().snapshots().await.ok().and_then(|s| s.into_iter().find(|s| s.environment_id == env.id));
        let snap = Snapshot {
            environment_id: env.id,
            status: if alive { 1 } else { 2 },
            taken_at: previous.as_ref().map(|p| p.taken_at).unwrap_or(now_unix() as i64),
            data: previous.map(|p| p.data).unwrap_or_else(|| json!({})),
            error: if alive { String::new() } else { "the edge agent has not polled recently".into() },
        };
        match state.store().put_snapshot(&snap).await {
            Ok(true) => notify_transition(state, env, &snap).await,
            Ok(false) => {}
            Err(e) => tracing::warn!(env = env.id, error = %e, "storing snapshot failed"),
        }
        return snap;
    }
    let result = match env.kind {
        k if k.is_docker() => docker_snapshot(state, env).await,
        k if k.is_kubernetes() => kube_snapshot(state, env).await,
        _ => Err(anyhow::anyhow!("snapshots not supported for this environment type yet")),
    };
    let snap = match result {
        Ok(data) => {
            Snapshot { environment_id: env.id, status: 1, taken_at: now_unix() as i64, data, error: String::new() }
        }
        Err(e) => Snapshot {
            environment_id: env.id,
            status: 2,
            taken_at: now_unix() as i64,
            data: json!({}),
            error: e.to_string(),
        },
    };
    match state.store().put_snapshot(&snap).await {
        Ok(true) => notify_transition(state, env, &snap).await,
        Ok(false) => {}
        Err(e) => tracing::warn!(env = env.id, error = %e, "storing snapshot failed"),
    }
    snap
}

/// Notifies an environment going down or coming back (only on a change of status).
async fn notify_transition(state: &AppState, env: &Environment, snap: &Snapshot) {
    use crate::notify::{self, kinds};
    use crane_store::NotificationLevel;
    let mut n = if snap.status == 1 {
        notify::new(
            NotificationLevel::Info,
            kinds::ENVIRONMENT_UP,
            format!("Environment {} is reachable again", env.name),
        )
    } else {
        let mut n =
            notify::new(NotificationLevel::Error, kinds::ENVIRONMENT_DOWN, format!("Environment {} is down", env.name));
        n.message = snap.error.clone();
        n
    };
    n.environment_id = Some(env.id);
    n.link = Some("/environments".into());
    notify::notify(state, n).await;
}

/// Snapshots every environment concurrently.
pub async fn snapshot_all(state: &AppState) {
    let envs = match state.store().environments().await {
        Ok(e) => e,
        Err(e) => {
            tracing::warn!(error = %e, "listing environments for snapshots failed");
            return;
        }
    };
    let mut set = tokio::task::JoinSet::new();
    for env in envs {
        let st = state.clone();
        set.spawn(async move { snapshot_environment(&st, &env).await });
    }
    while set.join_next().await.is_some() {}
}

/// Checks git stacks with auto-update every minute until `shutdown` fires.
pub fn spawn_git_auto_update(state: AppState, mut shutdown: tokio::sync::watch::Receiver<bool>) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(60));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = tick.tick() => {
                    crate::api::stacks::auto_update_tick(&state).await;
                    crate::api::gitops::check_tick(&state).await;
                }
                _ = shutdown.changed() => break,
            }
        }
        tracing::debug!("git auto-update job stopped");
    });
}

/// Runs [`snapshot_all`] at the current snapshot interval (`--snapshot-interval`, or
/// the administrator's setting, read on every check; 0 disables) until `shutdown`.
pub fn spawn_snapshots(state: AppState, mut shutdown: tokio::sync::watch::Receiver<bool>) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(10));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut last: Option<tokio::time::Instant> = None;
        loop {
            tokio::select! {
                _ = tick.tick() => {
                    let every = state.snapshot_interval().await;
                    if every > 0 && last.is_none_or(|l| l.elapsed() >= Duration::from_secs(every)) {
                        last = Some(tokio::time::Instant::now());
                        snapshot_all(&state).await;
                    }
                }
                _ = shutdown.changed() => break,
            }
        }
        tracing::debug!("snapshot job stopped");
    });
}
