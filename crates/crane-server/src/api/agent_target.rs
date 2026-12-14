//! Node routing for agents on a Swarm cluster. The agent lists the containers of every
//! node (each annotated with `Portainer.Agent.NodeName`) but runs a call on one
//! container or exec only on the node named by `X-PortainerAgent-Target`, answering 404
//! elsewhere. When a client does not name the node, we find it: the container's node
//! from a filtered list, an exec's node by asking each node. Answers are cached briefly.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::body::Body;
use crane_docker::engine::{EngineAddr, EngineClient};
use http_body_util::BodyExt;
use serde_json::Value;

const TTL: Duration = Duration::from_secs(120);

/// What a request path names on the engine.
#[derive(Debug, PartialEq, Eq)]
pub enum Subject<'a> {
    Container(&'a str),
    Exec(&'a str),
}

/// `/[vX.Y/]containers/{id}/...` (not `json`, `create`, `prune`) or `/[vX.Y/]exec/{id}/...`.
pub fn subject(path: &str) -> Option<Subject<'_>> {
    let mut parts = path.trim_start_matches('/').split('/');
    let mut first = parts.next()?;
    if first.starts_with('v') && first[1..].contains('.') {
        first = parts.next()?;
    }
    let id = parts.next().filter(|s| !s.is_empty())?;
    match first {
        "containers" if !matches!(id, "json" | "create" | "prune") => Some(Subject::Container(id)),
        "exec" => Some(Subject::Exec(id)),
        _ => None,
    }
}

/// (environment, container or exec id) → (node, when found).
type Nodes = HashMap<(i64, String), (String, Instant)>;

static CACHE: Mutex<Option<Nodes>> = Mutex::new(None);

fn cached(env: i64, id: &str) -> Option<String> {
    let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let m = g.get_or_insert_with(HashMap::new);
    m.retain(|_, (_, at)| at.elapsed() < TTL);
    m.get(&(env, id.to_owned())).map(|(n, _)| n.clone())
}

fn remember(env: i64, id: &str, node: &str) {
    CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(HashMap::new)
        .insert((env, id.to_owned()), (node.to_owned(), Instant::now()));
}

async fn get(client: &EngineClient<Body>, addr: &EngineAddr, path: &str) -> Option<(u16, Value)> {
    let req =
        axum::http::Request::get(format!("{}{path}", addr.base())).header("host", "docker").body(Body::empty()).ok()?;
    let res = tokio::time::timeout(Duration::from_secs(10), client.request(req)).await.ok()?.ok()?;
    let status = res.status().as_u16();
    let bytes = res.into_body().collect().await.ok()?.to_bytes();
    Some((status, serde_json::from_slice(&bytes).unwrap_or(Value::Null)))
}

fn node_of(c: &Value) -> Option<String> {
    c.get("Portainer")?.get("Agent")?.get("NodeName")?.as_str().filter(|n| !n.is_empty()).map(str::to_owned)
}

fn encode(v: &Value) -> String {
    url::form_urlencoded::byte_serialize(v.to_string().as_bytes()).collect()
}

/// The node to target for `path` on agent environment `env`, when it can be found.
pub async fn resolve(env: i64, client: &EngineClient<Body>, addr: &EngineAddr, path: &str) -> Option<String> {
    let subject = subject(path)?;
    let id = match &subject {
        Subject::Container(id) | Subject::Exec(id) => *id,
    };
    if let Some(n) = cached(env, id) {
        return Some(n);
    }
    let node = match subject {
        Subject::Container(id) => {
            // By id (prefix match), then by exact name.
            let by_id = serde_json::json!({ "id": [id] });
            let by_name = serde_json::json!({ "name": [format!("^/{id}$")] });
            let mut found = None;
            for f in [by_id, by_name] {
                if let Some((200, Value::Array(list))) =
                    get(client, addr, &format!("/containers/json?all=1&filters={}", encode(&f))).await
                    && let [one] = list.as_slice()
                {
                    found = node_of(one);
                    break;
                }
            }
            found?
        }
        Subject::Exec(id) => {
            // Exec ids are not listed: ask each node.
            let Some((200, Value::Array(nodes))) = get(client, addr, "/nodes").await else { return None };
            let names: Vec<String> = nodes
                .iter()
                .filter_map(|n| n.get("Description")?.get("Hostname")?.as_str().map(str::to_owned))
                .collect();
            let mut found = None;
            for n in names {
                let Ok(v) = axum::http::HeaderValue::from_str(&n) else { continue };
                let c = client.with_header(axum::http::HeaderName::from_static("x-portaineragent-target"), v);
                if let Some((200, _)) = get(&c, addr, &format!("/exec/{id}/json")).await {
                    found = Some(n);
                    break;
                }
            }
            found?
        }
    };
    remember(env, id, &node);
    Some(node)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subjects_of_paths() {
        assert_eq!(subject("/containers/abc/json"), Some(Subject::Container("abc")));
        assert_eq!(subject("/v1.41/containers/abc/logs"), Some(Subject::Container("abc")));
        assert_eq!(subject("/containers/abc"), Some(Subject::Container("abc")));
        assert_eq!(subject("/exec/e1/start"), Some(Subject::Exec("e1")));
        assert_eq!(subject("/v1.45/exec/e1/json"), Some(Subject::Exec("e1")));
        assert_eq!(subject("/containers/json"), None);
        assert_eq!(subject("/containers/create"), None);
        assert_eq!(subject("/v1.41/containers/prune"), None);
        assert_eq!(subject("/images/json"), None);
        assert_eq!(subject("/volumes/x"), None);
    }
}
