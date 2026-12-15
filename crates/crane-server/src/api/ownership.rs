//! Resource ownership in the Docker proxy (ADR 0007, compatible "resource controls").
//!
//! Applies only to callers whose roles in the environment are all ownership-restricted
//! (Standard user): lists are filtered, calls on one resource are checked against its
//! control (or its stack's, or `io.portainer.accesscontrol.*` labels), and what such a
//! caller creates becomes private to them. Resources without any grant are visible to
//! administrators and unrestricted roles only.

use std::collections::BTreeMap;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use crane_core::model::Environment;
use crane_core::ownership::{ResourceControl, kind, labels_allow};
use crane_docker::engine::{EngineAddr, EngineClient};
use http_body_util::BodyExt;
use serde_json::Value;

use super::auth::Auth;
use super::error::{ApiError, ApiResult};
use crate::state::AppState;

/// Compatible resource control id of a stack.
pub fn stack_resource_id(env: i64, name: &str) -> String {
    format!("{env}_{name}")
}

/// What a proxied Docker call touches, for ownership.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A list whose items are filtered (`kind`, and whether the body is `{"Volumes": [...]}`).
    List(i64),
    /// One resource by id or name.
    Item {
        kind: i64,
        id: String,
        delete: bool,
    },
    /// An exec instance (checked through its container).
    Exec(String),
    Create(i64),
    /// Not subject to ownership (images, system, events...).
    Other,
}

fn segments(path: &str) -> Vec<&str> {
    let mut segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if segs.first().is_some_and(|s| s.starts_with('v') && s[1..].chars().all(|c| c.is_ascii_digit() || c == '.')) {
        segs.remove(0);
    }
    segs
}

pub fn classify(method: &Method, path: &str) -> Target {
    let s = segments(path);
    let k = match s.first().copied() {
        Some("containers") => kind::CONTAINER,
        Some("volumes") => kind::VOLUME,
        Some("networks") => kind::NETWORK,
        Some("services") => kind::SERVICE,
        Some("secrets") => kind::SECRET,
        Some("configs") => kind::CONFIG,
        Some("exec") if s.len() >= 2 => return Target::Exec(s[1].to_owned()),
        _ => return Target::Other,
    };
    match (s.len(), s.get(1).copied()) {
        (1, _) if *method == Method::GET => Target::List(k),
        (2, Some("json")) if k == kind::CONTAINER && *method == Method::GET => Target::List(k),
        (2, Some("create")) if *method == Method::POST => Target::Create(k),
        (2, Some("prune")) => Target::Other, // needs Delete; prunes only unused resources
        (_, Some(id)) => Target::Item { kind: k, id: id.to_owned(), delete: *method == Method::DELETE && s.len() == 2 },
        _ => Target::Other,
    }
}

/// The caller's view: controls, names and stacks, loaded once per request.
pub struct Viewer {
    auth: Auth,
    team_names: Vec<String>,
    controls: Vec<ResourceControl>,
    /// Stack names in this environment → their control.
    stacks: BTreeMap<String, Option<ResourceControl>>,
}

impl Viewer {
    pub async fn load(state: &AppState, auth: &Auth, env: &Environment) -> ApiResult<Self> {
        let teams = state.store().teams().await?;
        let team_names =
            teams.into_iter().filter(|t| auth.principal.teams.contains(&t.id)).map(|t| t.name).collect::<Vec<_>>();
        let controls = state.store().resource_controls().await?;
        let mut stacks = BTreeMap::new();
        for s in state.store().stacks().await?.into_iter().filter(|s| s.environment_id == env.id) {
            let rid = stack_resource_id(env.id, &s.name);
            let rc = controls.iter().find(|c| c.resource_type == kind::STACK && c.resource_id == rid).cloned();
            stacks.insert(s.name, rc);
        }
        Ok(Self { auth: auth.clone(), team_names, controls, stacks })
    }

    /// Whether the caller may see `obj` (an engine JSON object of kind `k`).
    pub fn sees(&self, k: i64, obj: &Value) -> bool {
        let id = object_id(k, obj);
        let p = &self.auth.principal;
        if let Some(rc) = self.controls.iter().find(|c| {
            (c.resource_type == k && id.as_deref() == Some(c.resource_id.as_str()))
                || id.as_ref().is_some_and(|i| c.sub_resource_ids.contains(i))
        }) {
            return rc.allows(p);
        }
        let labels = object_labels(obj);
        if labels_allow(&labels, &self.auth.user.username, &self.team_names) {
            return true;
        }
        let project = labels.get("com.docker.compose.project").or_else(|| labels.get("com.docker.stack.namespace"));
        if let Some(Some(rc)) = project.and_then(|name| self.stacks.get(name)) {
            return rc.allows(p);
        }
        false
    }
}

pub fn object_id(k: i64, obj: &Value) -> Option<String> {
    let key = match k {
        kind::VOLUME => "Name",
        kind::SERVICE | kind::SECRET | kind::CONFIG => "ID",
        _ => "Id",
    };
    obj.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn object_labels(obj: &Value) -> BTreeMap<String, String> {
    let labels = obj
        .get("Labels")
        .filter(|l| l.is_object())
        .or_else(|| obj.get("Config").and_then(|c| c.get("Labels")))
        .or_else(|| obj.get("Spec").and_then(|c| c.get("Labels")));
    labels
        .and_then(Value::as_object)
        .map(|m| m.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned()))).collect())
        .unwrap_or_default()
}

/// Engine `GET` for ownership lookups.
pub async fn inspect(client: &EngineClient<Body>, addr: &EngineAddr, path: &str) -> Option<Value> {
    let req = Request::get(path).body(Body::empty()).ok()?;
    let res = crane_docker::proxy::forward(client, addr, req).await.ok()?;
    if !res.status().is_success() {
        return None;
    }
    let bytes = res.into_body().collect().await.ok()?.to_bytes();
    serde_json::from_slice(&bytes).ok()
}

pub fn inspect_path(k: i64, id: &str) -> String {
    let id: String = url::form_urlencoded::byte_serialize(id.as_bytes()).collect();
    match k {
        kind::CONTAINER => format!("/containers/{id}/json"),
        kind::VOLUME => format!("/volumes/{id}"),
        kind::NETWORK => format!("/networks/{id}"),
        kind::SERVICE => format!("/services/{id}"),
        kind::SECRET => format!("/secrets/{id}"),
        _ => format!("/configs/{id}"),
    }
}

/// Checks a call on one resource. Returns the canonical id (for cleanup on delete).
pub async fn check_item(
    viewer: &Viewer,
    client: &EngineClient<Body>,
    addr: &EngineAddr,
    k: i64,
    id: &str,
) -> ApiResult<Option<String>> {
    let denied = || ApiError::forbidden("Access denied to resource");
    let obj = inspect(client, addr, &inspect_path(k, id)).await.ok_or_else(denied)?;
    if viewer.sees(k, &obj) { Ok(object_id(k, &obj)) } else { Err(denied()) }
}

pub async fn check_exec(viewer: &Viewer, client: &EngineClient<Body>, addr: &EngineAddr, exec: &str) -> ApiResult<()> {
    let id: String = url::form_urlencoded::byte_serialize(exec.as_bytes()).collect();
    let e = inspect(client, addr, &format!("/exec/{id}/json")).await;
    let container = e
        .as_ref()
        .and_then(|e| e.get("ContainerID"))
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::forbidden("Access denied to resource"))?;
    check_item(viewer, client, addr, kind::CONTAINER, container).await.map(|_| ())
}

/// Filters a list response body.
pub fn filter_list(viewer: &Viewer, k: i64, body: &[u8]) -> Option<Vec<u8>> {
    let mut v: Value = serde_json::from_slice(body).ok()?;
    let items = if k == kind::VOLUME { v.get_mut("Volumes")? } else { &mut v };
    if let Some(arr) = items.as_array_mut() {
        arr.retain(|o| viewer.sees(k, o));
    }
    serde_json::to_vec(&v).ok()
}

/// Id of what a create call made, from its response.
pub fn created_id(k: i64, body: &[u8]) -> Option<String> {
    let v: Value = serde_json::from_slice(body).ok()?;
    match k {
        kind::VOLUME => v.get("Name"),
        kind::SERVICE => v.get("ID"),
        _ => v.get("Id").or_else(|| v.get("ID")),
    }
    .and_then(Value::as_str)
    .map(str::to_owned)
}

/// Makes a new resource private to its creator.
pub async fn own(state: &AppState, auth: &Auth, k: i64, id: &str) {
    let rc = ResourceControl {
        resource_type: k,
        resource_id: id.to_owned(),
        users: vec![auth.user.id],
        ..Default::default()
    };
    if let Err(e) = state.store().create_resource_control(&rc).await {
        tracing::warn!(kind = k, %id, error = %e, "recording resource ownership failed");
    }
}

/// Buffers a response body (lists, create results), keeping status and headers.
pub async fn buffer(res: axum::http::Response<Body>) -> ApiResult<(axum::http::response::Parts, Vec<u8>)> {
    let (mut parts, body) = res.into_parts();
    // The body is returned whole: chunked framing no longer applies.
    parts.headers.remove(axum::http::header::TRANSFER_ENCODING);
    let bytes = body
        .collect()
        .await
        .map_err(|e| ApiError::new(StatusCode::BAD_GATEWAY, "Reading the engine response failed", e.to_string()))?
        .to_bytes();
    Ok((parts, bytes.to_vec()))
}

// --- `/api/resource_controls` -----------------------------------------------------------

use axum::Json;
use axum::extract::{Path, State};
use crane_compat::ownership::{ResourceControl as RcDto, ResourceControlCreate, ResourceControlUpdate};

const KINDS: [i64; 8] = [
    kind::CONTAINER,
    kind::SERVICE,
    kind::VOLUME,
    kind::NETWORK,
    kind::SECRET,
    kind::STACK,
    kind::CONFIG,
    kind::CUSTOM_TEMPLATE,
];

async fn validate_subjects(state: &AppState, users: &[i64], teams: &[i64]) -> ApiResult<()> {
    for u in users {
        state.store().user(*u).await.map_err(|_| ApiError::bad_request(format!("Unknown user {u}")))?;
    }
    for t in teams {
        state.store().team(*t).await.map_err(|_| ApiError::bad_request(format!("Unknown team {t}")))?;
    }
    Ok(())
}

/// `POST /api/resource_controls` (administrators).
pub async fn create_control(
    State(state): State<AppState>,
    auth: Auth,
    body: axum::body::Bytes,
) -> ApiResult<Json<RcDto>> {
    auth.require_admin()?;
    let p: ResourceControlCreate = super::error::parse_body(&body)?;
    if !KINDS.contains(&p.kind) {
        return Err(ApiError::bad_request("Unsupported resource control Type"));
    }
    let id = p.resourceid.trim();
    if id.is_empty() || id.len() > 256 {
        return Err(ApiError::bad_request("ResourceID is required"));
    }
    validate_subjects(&state, &p.users, &p.teams).await?;
    let rc = ResourceControl {
        id: 0,
        resource_type: p.kind,
        resource_id: id.to_owned(),
        public: p.public,
        administrators_only: p.administratorsonly,
        users: p.users,
        teams: p.teams,
        sub_resource_ids: p.subresourceids,
    };
    let rc = state.store().create_resource_control(&rc).await.map_err(|e| match e {
        crane_store::StoreError::Conflict(_) => {
            ApiError::new(StatusCode::CONFLICT, "A resource control already exists for this resource", "")
        }
        e => e.into(),
    })?;
    Ok(Json((&rc).into()))
}

/// `PUT /api/resource_controls/{id}`: administrators, or a user the control lists
/// (who can neither make it administrators-only nor drop themselves from a private one).
pub async fn update_control(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: axum::body::Bytes,
) -> ApiResult<Json<RcDto>> {
    let mut rc = state.store().resource_control(id).await?;
    let admin = auth.principal.is_admin();
    if !admin && !rc.users.contains(&auth.user.id) {
        return Err(ApiError::forbidden("Access denied to resource"));
    }
    let p: ResourceControlUpdate = super::error::parse_body(&body)?;
    if !admin && (p.administratorsonly || (!p.public && !p.users.contains(&auth.user.id))) {
        return Err(ApiError::forbidden("Only administrators can take a resource away from its owner"));
    }
    validate_subjects(&state, &p.users, &p.teams).await?;
    let mut users = p.users;
    // An owner who opens a resource to everyone stays its owner (able to edit it).
    if !admin && !users.contains(&auth.user.id) {
        users.push(auth.user.id);
    }
    rc.public = p.public;
    rc.administrators_only = p.administratorsonly;
    rc.users = users;
    rc.teams = p.teams;
    Ok(Json((&state.store().update_resource_control(&rc).await?).into()))
}

/// `DELETE /api/resource_controls/{id}` (administrators).
pub async fn delete_control(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    auth.require_admin()?;
    state.store().delete_resource_control(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classification() {
        assert_eq!(classify(&Method::GET, "/v1.45/containers/json"), Target::List(kind::CONTAINER));
        assert_eq!(classify(&Method::GET, "/volumes"), Target::List(kind::VOLUME));
        assert_eq!(classify(&Method::POST, "/containers/create"), Target::Create(kind::CONTAINER));
        assert_eq!(
            classify(&Method::DELETE, "/containers/abc"),
            Target::Item { kind: kind::CONTAINER, id: "abc".into(), delete: true }
        );
        assert_eq!(
            classify(&Method::POST, "/containers/abc/start"),
            Target::Item { kind: kind::CONTAINER, id: "abc".into(), delete: false }
        );
        assert_eq!(classify(&Method::POST, "/exec/e1/start"), Target::Exec("e1".into()));
        assert_eq!(classify(&Method::GET, "/images/json"), Target::Other);
        assert_eq!(classify(&Method::POST, "/volumes/prune"), Target::Other);
    }

    #[test]
    fn ids_and_labels() {
        let c = serde_json::json!({"Id": "x", "Labels": {"a": "b"}});
        assert_eq!(object_id(kind::CONTAINER, &c).as_deref(), Some("x"));
        assert_eq!(object_labels(&c)["a"], "b");
        let s = serde_json::json!({"ID": "s", "Spec": {"Labels": {"k": "v"}}});
        assert_eq!(object_id(kind::SERVICE, &s).as_deref(), Some("s"));
        assert_eq!(object_labels(&s)["k"], "v");
        let inspected = serde_json::json!({"Id": "x", "Config": {"Labels": {"c": "d"}}});
        assert_eq!(object_labels(&inspected)["c"], "d");
        assert_eq!(created_id(kind::VOLUME, br#"{"Name":"v"}"#).as_deref(), Some("v"));
    }
}
