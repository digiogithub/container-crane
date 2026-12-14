//! Async edge agents (ADR 0010): `POST /api/endpoints/edge/async`. The agent pushes
//! Docker snapshots (a full one, then RFC 6902 patches against it) and fetches queued
//! commands; there is no tunnel. The Docker API of such an environment is served from
//! the latest snapshot, and the few writes the agent supports become queued commands.

use std::io::Read;

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use crane_compat::edge::async_mode::{self as am, Command, Request, Response as AsyncResponse};
use crane_core::model::Environment;
use crane_core::rbac::Access;
use crane_store::Snapshot;
use serde_json::{Value, json};

use super::auth::Auth;
use super::edge::{checkin_of, edge_env, record_agent, refused};
use super::error::{ApiError, ApiResult};
use super::ownership as own;
use crate::state::{AppState, now_unix};

/// Largest request body (compressed) and decompressed snapshot accepted.
const MAX_BODY: usize = 32 << 20;
const MAX_INFLATED: u64 = 64 << 20;
/// Most commands handed to the agent in one answer.
const BATCH: i64 = 50;
const NS: i64 = 1_000_000_000;

fn now_ns() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp_nanos().clamp(0, i64::MAX as i128) as i64
}

fn rfc3339(ns: i64) -> String {
    time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(ns))
        .ok()
        .and_then(|t| t.format(&time::format_description::well_known::Rfc3339).ok())
        .unwrap_or_else(|| "2000-01-01T00:00:00Z".into())
}

fn parse_ns(s: &str) -> Option<i64> {
    let t = time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339).ok()?;
    i64::try_from(t.unix_timestamp_nanos()).ok()
}

/// Whether an environment's agent runs in async mode (it posted to the async endpoint
/// last).
pub(crate) async fn is_async(state: &AppState, env: &Environment) -> ApiResult<bool> {
    Ok(env.kind.is_edge() && state.store().environment_config(env.id).await?["edge_async"] == true)
}

fn inflate(body: &[u8], gzip: bool) -> ApiResult<Vec<u8>> {
    if !gzip {
        return Ok(body.to_vec());
    }
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(body)
        .take(MAX_INFLATED + 1)
        .read_to_end(&mut out)
        .map_err(|_| ApiError::bad_request("Invalid gzip body"))?;
    if out.len() as u64 > MAX_INFLATED {
        return Err(ApiError::bad_request("Snapshot too large"));
    }
    Ok(out)
}

/// The summary stored as the environment's snapshot: the agent's Docker snapshot
/// without its raw engine data and diagnostics.
fn summary(docker: &Value) -> Value {
    let mut s = docker.clone();
    if let Some(m) = s.as_object_mut() {
        m.remove("DockerSnapshotRaw");
        m.remove("DiagnosticsData");
        m.remove("GpuUseList");
    }
    s
}

async fn store_summary(state: &AppState, env: &Environment, data: Value) -> ApiResult<()> {
    let snap = Snapshot { environment_id: env.id, status: 1, taken_at: now_unix() as i64, data, error: String::new() };
    state.store().put_snapshot(&snap).await?;
    Ok(())
}

/// The edge environment whose pinned edge ID the caller presents (403 otherwise).
async fn env_of_edge_id(state: &AppState, headers: &HeaderMap) -> ApiResult<i64> {
    let given = super::edge::header_str(headers, crane_docker::edge::HEADER_EDGE_ID).ok_or_else(refused)?;
    let mut found = None;
    for e in state.store().environments().await? {
        if !e.kind.is_edge() {
            continue;
        }
        let config = state.store().environment_config(e.id).await?;
        // Compare every candidate in constant time; IDs are unique UUIDs.
        if let Some(pinned) = config["edge_id"].as_str()
            && crate::tunnel::constant_time_eq(pinned.as_bytes(), given.as_bytes())
        {
            found = Some(e.id);
        }
    }
    found.ok_or_else(refused)
}

/// Applies a snapshot; returns whether a full one is needed.
async fn take_snapshot(state: &AppState, env: &Environment, s: am::Snapshot) -> ApiResult<bool> {
    let now = now_unix() as i64;
    if let Some(raw) = s.docker {
        let doc: Value = serde_json::from_str(raw.get()).map_err(|_| ApiError::bad_request("Invalid snapshot"))?;
        state.store().put_edge_snapshot(env.id, raw.get(), raw.get(), now).await?;
        store_summary(state, env, summary(&doc)).await?;
    } else if let Some(ops) = s.docker_patch {
        let Some((baseline, _)) = state.store().edge_snapshot(env.id).await? else { return Ok(true) };
        // The agent diffs against the last full snapshot it sent; a different hash means
        // it moved on without us (or we lost it): ask for a full one.
        if s.docker_hash != Some(am::fnv1a32(baseline.as_bytes())) {
            tracing::debug!(env = env.id, "async edge patch against an unknown baseline; asking for a full snapshot");
            return Ok(true);
        }
        let mut doc: Value = serde_json::from_str(&baseline).map_err(ApiError::internal)?;
        if let Err(e) = am::apply_patch(&mut doc, &ops) {
            tracing::debug!(env = env.id, error = %e, "async edge patch did not apply; asking for a full snapshot");
            return Ok(true);
        }
        state.store().set_edge_current(env.id, &doc.to_string(), now).await?;
        store_summary(state, env, summary(&doc)).await?;
    }
    if let Some(k) = s.kubernetes {
        store_summary(state, env, summary(&k)).await?;
    }
    Ok(false)
}

/// `POST /api/endpoints/edge/async`: an async agent's ping, snapshot or command poll.
/// Authenticated like the other edge calls by the environment's pinned edge ID; an
/// agent without an environment (global key) is refused.
pub async fn poll(State(state): State<AppState>, headers: HeaderMap, body: Body) -> ApiResult<Response> {
    // Authenticate before reading or decompressing anything large: the edge ID names
    // the environment (each one is pinned to a single environment).
    let id = env_of_edge_id(&state, &headers).await?;
    let (mut env, config, _) = edge_env(&state, id, &headers).await?;
    let raw = axum::body::to_bytes(body, MAX_BODY).await.map_err(|_| ApiError::bad_request("Body too large"))?;
    let gzip = headers
        .get(header::CONTENT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("gzip"));
    let req: Request =
        serde_json::from_slice(&inflate(&raw, gzip)?).map_err(|_| ApiError::bad_request("Invalid body"))?;
    if req.endpoint_id.is_some_and(|e| e != id) {
        return Err(refused());
    }
    let (_, version) = record_agent(&state, &mut env, &config, &headers, true).await?;
    let checkin = checkin_of(&state, &config);
    state.tunnels().poll(id, now_unix(), version, std::time::Duration::from_secs(checkin));
    let need_full_snapshot = match req.snapshot {
        Some(s) => take_snapshot(&state, &env, s).await?,
        None => false,
    };
    let commands = match req.command_timestamp.as_deref() {
        Some(ts) => {
            let done = parse_ns(ts).unwrap_or(0);
            state
                .store()
                .pending_edge_commands(id, done, BATCH)
                .await?
                .into_iter()
                .map(|c| Command {
                    id: c.id,
                    kind: c.kind,
                    endpoint_id: id,
                    timestamp: rfc3339(c.created_ns),
                    op: c.op,
                    path: String::new(),
                    value: serde_json::from_str(&c.value).unwrap_or(Value::Null),
                })
                .collect()
        }
        None => vec![],
    };
    let secs = |s: u64| i64::try_from(s).unwrap_or(i64::MAX / NS).min(i64::MAX / NS) * NS;
    Ok(axum::Json(AsyncResponse {
        ping_interval: secs(checkin),
        snapshot_interval: secs(state.config().edge_async_snapshot_interval.max(1)),
        command_interval: secs(checkin),
        endpoint_id: id,
        commands,
        need_full_snapshot,
    })
    .into_response())
}

// --- Docker API of an async environment ---------------------------------------------------

fn not_here() -> ApiError {
    ApiError::new(StatusCode::NOT_IMPLEMENTED, "Not available for this environment", crate::state::ASYNC_EDGE)
}

fn json_response(v: &Value) -> Response {
    ([(header::CONTENT_TYPE, "application/json")], v.to_string()).into_response()
}

fn query_flag(query: Option<&str>, key: &str) -> bool {
    query.is_some_and(|q| {
        url::form_urlencoded::parse(q.as_bytes()).any(|(k, v)| k == key && matches!(v.as_ref(), "1" | "true" | "True"))
    })
}

/// A resource name or id taken from the path.
fn name(seg: &str) -> ApiResult<String> {
    let n = percent_decode(seg);
    if n.is_empty() || n.len() > 512 || n.chars().any(char::is_control) {
        return Err(ApiError::bad_request("Invalid name"));
    }
    Ok(n)
}

fn percent_decode(s: &str) -> String {
    url::form_urlencoded::parse(format!("x={}", s.replace('+', "%2B")).as_bytes())
        .next()
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default()
}

/// The Docker API of an async edge environment (after the proxy's permission checks):
/// reads from the latest snapshot, a few writes queued as commands, 501 otherwise.
pub(crate) async fn docker(
    state: &AppState,
    auth: &Auth,
    env: &Environment,
    acc: &Access,
    method: &Method,
    path: &str,
    query: Option<&str>,
) -> ApiResult<Response> {
    let restricted = acc.ownership_restricted && !acc.admin;
    let segs: Vec<&str> = path.trim_matches('/').split('/').collect();
    if *method == Method::GET || *method == Method::HEAD {
        if segs == ["_ping"] {
            return Ok("OK".into_response());
        }
        let Some((_, current)) = state.store().edge_snapshot(env.id).await? else {
            return Err(ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "No snapshot yet",
                "The async edge agent has not sent a snapshot yet",
            ));
        };
        let doc: Value = serde_json::from_str(&current).map_err(ApiError::internal)?;
        let raw = &doc["DockerSnapshotRaw"];
        let body = match segs.as_slice() {
            ["version"] => raw["Version"].clone(),
            ["info"] => raw["Info"].clone(),
            ["containers", "json"] => {
                let all = query_flag(query, "all");
                let list = raw["Containers"].as_array().cloned().unwrap_or_default();
                Value::Array(list.into_iter().filter(|c| all || c["State"] == "running").collect())
            }
            ["images", "json"] => raw["Images"].clone(),
            ["volumes"] => raw["Volumes"].clone(),
            ["networks"] => raw["Networks"].clone(),
            _ => return Err(not_here()),
        };
        let body = if body.is_null() { json!([]) } else { body };
        if restricted && let own::Target::List(kind) = own::classify(method, path) {
            let viewer = own::Viewer::load(state, auth, env).await?;
            let filtered = own::filter_list(&viewer, kind, body.to_string().as_bytes())
                .ok_or_else(|| ApiError::internal("unexpected snapshot shape"))?;
            return Ok(([(header::CONTENT_TYPE, "application/json")], filtered).into_response());
        }
        return Ok(json_response(&body));
    }
    // Writes: only what the agent can run, and only for users not limited to the
    // resources they own (ownership cannot be checked without inspecting the engine).
    let (kind, op, value) = match (method, segs.as_slice()) {
        (&Method::POST, ["containers", id, action @ ("start" | "stop" | "restart" | "kill")]) => {
            let n = name(id)?;
            (
                "container",
                *action,
                json!({"ContainerName": n, "ContainerOperation": action, "ContainerStartOptions": {}}),
            )
        }
        (&Method::DELETE, ["containers", id]) => (
            "container",
            "delete",
            json!({"ContainerName": name(id)?, "ContainerOperation": "delete", "ContainerRemoveOptions": {
                "Force": query_flag(query, "force"), "RemoveVolumes": query_flag(query, "v")}}),
        ),
        (&Method::DELETE, ["images", rest @ ..]) if !rest.is_empty() => (
            "image",
            "delete",
            json!({"ImageName": name(&rest.join("/"))?, "ImageOperation": "delete", "ImageRemoveOptions": {
                "Force": query_flag(query, "force"), "PruneChildren": !query_flag(query, "noprune")}}),
        ),
        (&Method::DELETE, ["volumes", id]) => (
            "volume",
            "delete",
            json!({"VolumeName": name(id)?, "VolumeOperation": "delete", "ForceRemove": query_flag(query, "force")}),
        ),
        _ => return Err(not_here()),
    };
    if restricted {
        return Err(ApiError::forbidden(
            "Changes on async edge environments are limited to users who are not restricted to their own resources",
        ));
    }
    let cmd = state.store().queue_edge_command(env.id, kind, op, &value.to_string(), now_ns()).await?;
    tracing::info!(env = env.id, user = %auth.user.username, kind, op, command = cmd.id, "async edge command queued");
    Ok((
        StatusCode::ACCEPTED,
        axum::Json(json!({"message": "Queued for the agent's next command poll", "commandId": cmd.id})),
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Request as HttpRequest;
    use clap::Parser;
    use std::io::Write;
    use tower::ServiceExt;

    async fn call(
        app: &axum::Router,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Vec<u8>,
    ) -> (StatusCode, Value) {
        let mut b = HttpRequest::builder().method(method).uri(path).header("content-type", "application/json");
        for (k, v) in headers {
            b = b.header(*k, *v);
        }
        let res = app.clone().oneshot(b.body(Body::from(body)).unwrap()).await.unwrap();
        let status = res.status();
        let bytes = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    fn gz(v: &Value) -> Vec<u8> {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(v.to_string().as_bytes()).unwrap();
        e.finish().unwrap()
    }

    fn docker_snapshot(status: &str) -> Value {
        json!({
            "Time": 1, "DockerVersion": "29.0", "ContainerCount": 2, "RunningContainerCount": 1,
            "DockerSnapshotRaw": {
                "Containers": [
                    {"Id": "aaa", "Names": ["/web"], "State": "running", "Status": status},
                    {"Id": "bbb", "Names": ["/old"], "State": "exited", "Status": "Exited (0)"}
                ],
                "Images": [{"Id": "sha256:1", "RepoTags": ["alpine:latest"]}],
                "Volumes": {"Volumes": [{"Name": "data"}], "Warnings": null},
                "Networks": [{"Name": "bridge"}],
                "Info": {"ID": "x", "NCPU": 4}, "Version": {"Version": "29.0"}
            },
            "DiagnosticsData": {"Log": "noise"}
        })
    }

    #[tokio::test]
    async fn async_agent_snapshots_and_commands() {
        let tmp = tempfile::tempdir().unwrap();
        let pw = tmp.path().join("pw");
        std::fs::write(&pw, "admin-password-123").unwrap();
        let config = crate::config::Config::parse_from([
            "container-crane",
            "--data",
            tmp.path().join("data").to_str().unwrap(),
            "--admin-password-file",
            pw.to_str().unwrap(),
            "--tunnel-addr",
            "127.0.0.1:0",
            "--edge-checkin-interval",
            "7",
        ]);
        let state = AppState::open(config).await.unwrap();
        let app = crate::api::router(state.clone());
        let login = json!({"Username": "admin", "Password": "admin-password-123"}).to_string().into_bytes();
        let (_, jwt) = call(&app, "POST", "/api/auth", &[], login).await;
        let bearer = format!("Bearer {}", jwt["jwt"].as_str().unwrap());
        let admin = [("Authorization", bearer.as_str())];
        let new = json!({"name": "edge", "kind": "docker_edge_agent", "url": "http://127.0.0.1:9000"});
        let (st, env) = call(&app, "POST", "/api/crane/environments", &admin, new.to_string().into_bytes()).await;
        assert_eq!(st, StatusCode::CREATED, "{env}");
        let id = env["id"].as_i64().unwrap();
        let edge_id = env["edge"]["edge_id"].as_str().unwrap().to_owned();
        let other = json!({"name": "other", "kind": "docker_edge_agent", "url": "http://127.0.0.1:9000"});
        let (_, other) = call(&app, "POST", "/api/crane/environments", &admin, other.to_string().into_bytes()).await;
        let agent = [
            ("X-PortainerAgent-EdgeID", edge_id.as_str()),
            ("Portainer-Agent", "2.27.9"),
            ("Portainer-Agent-Platform", "1"),
        ];
        let gzipped = [
            ("X-PortainerAgent-EdgeID", edge_id.as_str()),
            ("Portainer-Agent", "2.27.9"),
            ("Portainer-Agent-Platform", "1"),
            ("Content-Encoding", "gzip"),
        ];
        let url = "/api/endpoints/edge/async";

        // Unknown or missing edge IDs, and another environment's id, are refused before
        // the body is read.
        let ping = json!({"endpointId": id, "metaFields": null}).to_string().into_bytes();
        assert_eq!(call(&app, "POST", url, &[], ping.clone()).await.0, StatusCode::FORBIDDEN);
        let wrong = [("X-PortainerAgent-EdgeID", "0b8e3f2a-6c1d-4e5f-9a7b-8c9d0e1f2a3b")];
        assert_eq!(call(&app, "POST", url, &wrong, ping.clone()).await.0, StatusCode::FORBIDDEN);
        let theirs = json!({"endpointId": other["id"]}).to_string().into_bytes();
        assert_eq!(call(&app, "POST", url, &agent, theirs).await.0, StatusCode::FORBIDDEN);

        // A ping associates the agent in async mode and sets its intervals.
        let (st, r) = call(&app, "POST", url, &agent, ping).await;
        assert_eq!(st, StatusCode::OK, "{r}");
        assert_eq!(r["endpointID"], id);
        assert_eq!((r["pingInterval"].as_i64(), r["commandInterval"].as_i64()), (Some(7 * NS), Some(7 * NS)));
        assert_eq!(r["snapshotInterval"].as_i64(), Some(60 * NS));
        assert_eq!((&r["commands"], &r["needFullSnapshot"]), (&json!([]), &json!(false)));
        let (_, all_envs) = call(&app, "GET", "/api/crane/environments", &admin, vec![]).await;
        let e = all_envs.as_array().unwrap().iter().find(|e| e["id"] == id).unwrap().clone();
        assert_eq!(
            (&e["edge"]["async_mode"], &e["edge"]["associated"], &e["edge"]["heartbeat"]),
            (&json!(true), &json!(true), &json!(true)),
            "{e}"
        );
        let (_, c) = call(&app, "GET", &format!("/api/endpoints/{id}"), &admin, vec![]).await;
        assert_eq!(
            c["Edge"],
            json!({"AsyncMode": true, "PingInterval": 7, "SnapshotInterval": 60, "CommandInterval": 7})
        );
        let (_, l) = call(&app, "GET", "/api/endpoints?edgeAsync=false", &admin, vec![]).await;
        assert_eq!(l.as_array().unwrap().iter().map(|e| e["Name"].clone()).collect::<Vec<_>>(), [json!("other")]);

        // Before any snapshot, reads say so; the tunnel is never used.
        let docker = format!("/api/endpoints/{id}/docker");
        let (st, _) = call(&app, "GET", &format!("{docker}/containers/json"), &admin, vec![]).await;
        assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE);

        // A full snapshot, then a patch against it.
        let full = json!({"commandTimestamp": "2000-01-01T00:00:00Z", "snapshot": {"docker": docker_snapshot("Up 1s")}, "endpointId": id});
        let (st, r) = call(&app, "POST", url, &gzipped, gz(&full)).await;
        assert_eq!((st, &r["needFullSnapshot"]), (StatusCode::OK, &json!(false)), "{r}");
        let (_, list) = call(&app, "GET", &format!("{docker}/v1.45/containers/json"), &admin, vec![]).await;
        assert_eq!(list.as_array().map(Vec::len), Some(1), "running only: {list}");
        let (_, all) = call(&app, "GET", &format!("{docker}/containers/json?all=1"), &admin, vec![]).await;
        assert_eq!(all.as_array().map(Vec::len), Some(2));
        assert_eq!(
            call(&app, "GET", &format!("{docker}/volumes"), &admin, vec![]).await.1["Volumes"][0]["Name"],
            "data"
        );
        assert_eq!(call(&app, "GET", &format!("{docker}/info"), &admin, vec![]).await.1["NCPU"], 4);
        let (st, _) = call(&app, "GET", &format!("{docker}/containers/aaa/json"), &admin, vec![]).await;
        assert_eq!(st, StatusCode::NOT_IMPLEMENTED);
        let (_, c) = call(&app, "GET", &format!("/api/endpoints/{id}"), &admin, vec![]).await;
        let snap = &c["Snapshots"][0];
        assert_eq!((&snap["RunningContainerCount"], &snap["DockerVersion"]), (&json!(1), &json!("29.0")), "{c}");
        assert!(snap.get("DockerSnapshotRaw").is_none() && snap.get("DiagnosticsData").is_none());

        // The hash is over the exact bytes of the baseline as sent.
        let baseline = docker_snapshot("Up 1s").to_string();
        let hash = am::fnv1a32(baseline.as_bytes());
        let patch = |h: u32| {
            json!({"snapshot": {"dockerPatch": [
            {"op": "replace", "path": "/DockerSnapshotRaw/Containers/0/Status", "value": "Up 2m"}], "dockerHash": h}, "endpointId": id})
        };
        let (_, r) = call(&app, "POST", url, &gzipped, gz(&patch(hash))).await;
        assert_eq!(r["needFullSnapshot"], false, "{r}");
        let (_, list) = call(&app, "GET", &format!("{docker}/containers/json"), &admin, vec![]).await;
        assert_eq!(list[0]["Status"], "Up 2m");
        let (_, r) = call(&app, "POST", url, &gzipped, gz(&patch(hash ^ 1))).await;
        assert_eq!(r["needFullSnapshot"], true, "unknown baseline");
        let bad = json!({"snapshot": {"dockerPatch": [{"op": "remove", "path": "/Nope"}], "dockerHash": hash}, "endpointId": id});
        assert_eq!(
            call(&app, "POST", url, &gzipped, gz(&bad)).await.1["needFullSnapshot"],
            true,
            "patch does not apply"
        );

        // Writes become commands, handed out on command polls until acknowledged.
        let (st, q) = call(&app, "POST", &format!("{docker}/containers/web/stop"), &admin, vec![]).await;
        assert_eq!(st, StatusCode::ACCEPTED, "{q}");
        let (st, _) = call(&app, "DELETE", &format!("{docker}/images/alpine:latest?force=1"), &admin, vec![]).await;
        assert_eq!(st, StatusCode::ACCEPTED);
        let (st, _) = call(&app, "POST", &format!("{docker}/containers/create"), &admin, b"{}".to_vec()).await;
        assert_eq!(st, StatusCode::NOT_IMPLEMENTED, "not something the agent runs");
        let ping = json!({"endpointId": id}).to_string().into_bytes();
        assert_eq!(call(&app, "POST", url, &agent, ping).await.1["commands"], json!([]), "pings get no commands");
        let poll = |ts: &str| json!({"commandTimestamp": ts, "endpointId": id}).to_string().into_bytes();
        let (_, r) = call(&app, "POST", url, &agent, poll("2000-01-01T00:00:00Z")).await;
        let cmds = r["commands"].as_array().unwrap().clone();
        assert_eq!(cmds.len(), 2, "{r}");
        assert_eq!(
            (&cmds[0]["type"], &cmds[0]["value"]["ContainerName"], &cmds[0]["value"]["ContainerOperation"]),
            (&json!("container"), &json!("web"), &json!("stop"))
        );
        assert_eq!(
            (&cmds[1]["type"], &cmds[1]["value"]["ImageName"], &cmds[1]["value"]["ImageRemoveOptions"]["Force"]),
            (&json!("image"), &json!("alpine:latest"), &json!(true))
        );
        assert_eq!(cmds[0]["endpointID"], id);
        let first = cmds[0]["timestamp"].as_str().unwrap();
        let (_, r) = call(&app, "POST", url, &agent, poll(first)).await;
        assert_eq!(r["commands"].as_array().map(Vec::len), Some(1), "the first one was acknowledged");
        let last = cmds[1]["timestamp"].as_str().unwrap();
        assert_eq!(call(&app, "POST", url, &agent, poll(last)).await.1["commands"], json!([]));

        // De-association forgets the mode, the queue and the snapshot.
        assert_eq!(
            call(&app, "PUT", &format!("/api/endpoints/{id}/association"), &admin, vec![]).await.0,
            StatusCode::NO_CONTENT
        );
        assert_eq!(state.store().edge_snapshot(id).await.unwrap(), None);
        let (_, all_envs) = call(&app, "GET", "/api/crane/environments", &admin, vec![]).await;
        let e = all_envs.as_array().unwrap().iter().find(|e| e["id"] == id).unwrap().clone();
        assert_eq!(e["edge"]["async_mode"], false);
    }

    #[test]
    fn timestamps_round_trip() {
        let ns = 1_797_280_000_123_456_789;
        let s = rfc3339(ns);
        assert_eq!(s, "2026-12-14T20:26:40.123456789Z");
        assert_eq!(parse_ns(&s), Some(ns));
        assert_eq!(parse_ns("2000-01-01T00:00:00Z"), Some(946_684_800 * NS));
        assert_eq!(parse_ns("nope"), None);
    }
}
