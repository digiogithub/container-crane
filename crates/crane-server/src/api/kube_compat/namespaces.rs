//! Namespaces: list, details, create/update with a CPU/memory ResourceQuota, batch
//! delete and the "system" flag.
//!
//! The system flag lives in the environment's configuration JSON under
//! [`SYSTEM_KEY`] (`{"name": true|false}`), overriding the defaults in
//! [`DEFAULT_SYSTEM`]. The owner is stored in the [`OWNER_ANNOTATION`] annotation.

use std::collections::BTreeMap;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use crane_compat::kubernetes::{NamespaceDetails, NamespaceInfo, ResourceQuotaInput, StringMap, SystemToggle};
use crane_core::rbac::Permission;
use k8s_openapi::api::core::v1::{Event, Namespace, ResourceQuota, ResourceQuotaSpec};
use k8s_openapi::apimachinery::pkg::api::resource::Quantity;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use kube::Api;
use kube::api::{ListParams, PostParams};
use serde_json::{Map, Value};

use super::{Ctx, annotations, flag, kube_err, parse_kube, ts};
use crate::api::auth::Auth;
use crate::api::error::{ApiError, ApiResult};
use crate::state::AppState;

/// Namespaces treated as system namespaces unless overridden.
pub const DEFAULT_SYSTEM: [&str; 3] = ["kube-system", "kube-public", "kube-node-lease"];
/// Key of the system-flag overrides in the environment configuration.
const SYSTEM_KEY: &str = "kubernetes_system_namespaces";
/// Annotation holding the namespace owner (a username).
pub const OWNER_ANNOTATION: &str = "crane.dev/namespace-owner";
/// Owner label the reference product sets on namespaces it created; read so clusters
/// migrated from it keep their owners.
const IMPORTED_OWNER_LABEL: &str = "io.portainer.kubernetes.resourcepool.owner";

/// Name of the quota this API manages in a namespace.
pub fn quota_name(ns: &str) -> String {
    format!("crane-rq-{ns}")
}

/// Whether `name` is a system namespace, given the stored overrides.
pub fn is_system(name: &str, overrides: &Map<String, Value>) -> bool {
    overrides.get(name).and_then(Value::as_bool).unwrap_or(DEFAULT_SYSTEM.contains(&name))
}

pub(super) async fn overrides(state: &AppState, env: i64) -> ApiResult<Map<String, Value>> {
    let c = state.store().environment_config(env).await?;
    Ok(c.get(SYSTEM_KEY).and_then(Value::as_object).cloned().unwrap_or_default())
}

/// Whether `s` is a Kubernetes quantity (`500m`, `2`, `1.5`, `512Mi`, `1G`, `1e3`).
pub fn valid_quantity(s: &str) -> bool {
    const SUFFIXES: [&str; 14] = ["Ki", "Mi", "Gi", "Ti", "Pi", "Ei", "n", "u", "m", "k", "M", "G", "T", "P"];
    let s = s.trim();
    let num_end = s.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(s.len());
    let (num, suffix) = s.split_at(num_end);
    let num_ok = !num.is_empty() && num.parse::<f64>().is_ok_and(|n| n >= 0.0);
    let suffix_ok = suffix.is_empty()
        || SUFFIXES.contains(&suffix)
        || suffix == "E"
        || (suffix.starts_with(['e', 'E']) && suffix[1..].parse::<i32>().is_ok());
    num_ok && suffix_ok
}

/// The quota for `ns` from a CPU/memory input: requests and limits are both set to the
/// given values. Returns `None` when the input disables the quota.
pub fn quota_for(ns: &str, q: &ResourceQuotaInput) -> ApiResult<Option<ResourceQuota>> {
    if !q.enabled {
        return Ok(None);
    }
    let mut hard = BTreeMap::new();
    for (res, v) in [("cpu", q.cpu.trim()), ("memory", q.memory.trim())] {
        if v.is_empty() || v == "0" {
            continue;
        }
        if !valid_quantity(v) {
            return Err(ApiError::bad_request(format!("Invalid {res} quantity {v}")));
        }
        hard.insert(format!("requests.{res}"), Quantity(v.to_owned()));
        hard.insert(format!("limits.{res}"), Quantity(v.to_owned()));
    }
    if hard.is_empty() {
        return Err(ApiError::bad_request("An enabled resource quota needs a CPU or memory limit"));
    }
    Ok(Some(ResourceQuota {
        metadata: ObjectMeta { name: Some(quota_name(ns)), namespace: Some(ns.to_owned()), ..Default::default() },
        spec: Some(ResourceQuotaSpec { hard: Some(hard), ..Default::default() }),
        ..Default::default()
    }))
}

/// The quota shown for a namespace: ours if present, else the first one.
fn pick_quota<'a>(ns: &str, quotas: &'a [ResourceQuota]) -> Option<&'a ResourceQuota> {
    let in_ns = || quotas.iter().filter(|q| q.metadata.namespace.as_deref() == Some(ns));
    in_ns().find(|q| q.metadata.name.as_deref() == Some(quota_name(ns).as_str())).or_else(|| in_ns().next())
}

pub fn owner_of(ns: &Namespace) -> String {
    let m = &ns.metadata;
    m.annotations
        .as_ref()
        .and_then(|a| a.get(OWNER_ANNOTATION))
        .or_else(|| m.labels.as_ref().and_then(|l| l.get(IMPORTED_OWNER_LABEL)))
        .cloned()
        .unwrap_or_default()
}

pub fn info(
    ns: &Namespace,
    overrides: &Map<String, Value>,
    quota: Option<&ResourceQuota>,
    unhealthy: i64,
) -> NamespaceInfo {
    let name = ns.metadata.name.clone().unwrap_or_default();
    NamespaceInfo {
        id: ns.metadata.uid.clone().unwrap_or_default(),
        status: ns.status.as_ref().and_then(|s| serde_json::to_value(s).ok()).unwrap_or(Value::Null),
        annotations: annotations(&ns.metadata),
        creation_date: ts(ns.metadata.creation_timestamp.as_ref()),
        namespace_owner: owner_of(ns),
        is_system: is_system(&name, overrides),
        is_default: name == "default",
        resource_quota: quota.and_then(|q| serde_json::to_value(q).ok()),
        unhealthy_event_count: unhealthy,
        name,
    }
}

async fn quotas(ctx: &Ctx, ns: Option<&str>) -> ApiResult<Vec<ResourceQuota>> {
    ctx.list::<ResourceQuota>(ns, &ListParams::default()).await
}

async fn warnings(ctx: &Ctx, ns: Option<&str>) -> ApiResult<BTreeMap<String, i64>> {
    let events = ctx.list::<Event>(ns, &ListParams::default().fields("type=Warning")).await?;
    let mut m = BTreeMap::new();
    for e in events {
        *m.entry(e.metadata.namespace.unwrap_or_default()).or_insert(0) += 1;
    }
    Ok(m)
}

async fn visible_namespaces(ctx: &Ctx) -> ApiResult<Vec<Namespace>> {
    let list = Api::<Namespace>::all(ctx.client.clone()).list(&ListParams::default()).await.map_err(kube_err)?;
    Ok(list.items.into_iter().filter(|n| ctx.sees(n.metadata.name.as_deref().unwrap_or(""))).collect())
}

/// `GET /api/kubernetes/{id}/namespaces` (`withResourceQuota`, `withUnhealthyEvents`).
pub async fn list(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    Query(q): Query<BTreeMap<String, String>>,
) -> ApiResult<Json<Vec<NamespaceInfo>>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::EnvironmentRead).await?;
    let ov = overrides(&state, ctx.env.id).await?;
    let namespaces = visible_namespaces(&ctx).await?;
    let quotas = if flag(&q, "withResourceQuota") { quotas(&ctx, None).await? } else { vec![] };
    let warn = if flag(&q, "withUnhealthyEvents") { warnings(&ctx, None).await? } else { BTreeMap::new() };
    Ok(Json(
        namespaces
            .iter()
            .map(|n| {
                let name = n.metadata.name.as_deref().unwrap_or("");
                info(n, &ov, pick_quota(name, &quotas), warn.get(name).copied().unwrap_or(0))
            })
            .collect(),
    ))
}

/// `GET /api/kubernetes/{id}/namespaces/count`.
pub async fn count(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<Json<usize>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::EnvironmentRead).await?;
    Ok(Json(visible_namespaces(&ctx).await?.len()))
}

async fn details(state: &AppState, ctx: &Ctx, ns: &str, with_quota: bool) -> ApiResult<NamespaceInfo> {
    let n = Api::<Namespace>::all(ctx.client.clone()).get(ns).await.map_err(kube_err)?;
    let ov = overrides(state, ctx.env.id).await?;
    let quotas = if with_quota { quotas(ctx, Some(ns)).await? } else { vec![] };
    let warn = warnings(ctx, Some(ns)).await?;
    Ok(info(&n, &ov, pick_quota(ns, &quotas), warn.get(ns).copied().unwrap_or(0)))
}

/// `GET /api/kubernetes/{id}/namespaces/{ns}` (`withResourceQuota`).
pub async fn get_one(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns)): Path<(i64, String)>,
    Query(q): Query<BTreeMap<String, String>>,
) -> ApiResult<Json<NamespaceInfo>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::EnvironmentRead).await?;
    ctx.namespace(&ns)?;
    Ok(Json(details(&state, &ctx, &ns, flag(&q, "withResourceQuota")).await?))
}

/// Creates, replaces or removes the managed quota of `ns`.
async fn apply_quota(state: &AppState, ctx: &Ctx, ns: &str, q: &ResourceQuotaInput) -> ApiResult<()> {
    let api: Api<ResourceQuota> = ctx.api(Some(ns));
    let existing = quotas(ctx, Some(ns)).await?;
    let current = pick_quota(ns, &existing);
    let want = quota_for(ns, q)?;
    if let Some(w) = &want {
        super::overcommit::check(state, ctx, ns, w).await?;
    }
    match (want, current) {
        (Some(mut want), Some(cur)) => {
            let name = cur.metadata.name.clone().unwrap_or_else(|| quota_name(ns));
            want.metadata.name = Some(name.clone());
            want.metadata.resource_version = cur.metadata.resource_version.clone();
            want.metadata.labels = cur.metadata.labels.clone();
            want.metadata.annotations = cur.metadata.annotations.clone();
            api.replace(&name, &PostParams::default(), &want).await.map_err(kube_err)?;
        }
        (Some(want), None) => {
            api.create(&PostParams::default(), &want).await.map_err(kube_err)?;
        }
        (None, Some(cur)) => {
            let name = cur.metadata.name.clone().unwrap_or_default();
            api.delete(&name, &Default::default()).await.map_err(kube_err)?;
        }
        (None, None) => {}
    }
    Ok(())
}

fn namespace_name(name: &str) -> ApiResult<()> {
    if crane_kube::exec::valid_name(name, 63) && !name.contains('.') {
        Ok(())
    } else {
        Err(ApiError::bad_request("Invalid namespace name"))
    }
}

/// `POST /api/kubernetes/{id}/namespaces`: creates a namespace and its quota.
pub async fn create(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<Json<Namespace>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::KubernetesNamespaceManage).await?;
    ctx.cluster()?;
    let p: NamespaceDetails = parse_kube(&body)?;
    namespace_name(&p.name)?;
    let quota = match &p.resourcequota {
        Some(q) => quota_for(&p.name, q)?,
        None => None,
    };
    if let Some(q) = &quota {
        super::overcommit::check(&state, &ctx, &p.name, q).await?;
    }
    let mut ann: StringMap = p.annotations.clone().unwrap_or_default();
    let owner = if p.owner.is_empty() { auth.user.username.clone() } else { p.owner.clone() };
    ann.insert(OWNER_ANNOTATION.into(), owner);
    let ns = Namespace {
        metadata: ObjectMeta { name: Some(p.name.clone()), annotations: Some(ann), ..Default::default() },
        ..Default::default()
    };
    let created =
        Api::<Namespace>::all(ctx.client.clone()).create(&PostParams::default(), &ns).await.map_err(kube_err)?;
    if let Some(q) = quota {
        ctx.api::<ResourceQuota>(Some(&p.name)).create(&PostParams::default(), &q).await.map_err(kube_err)?;
    }
    tracing::info!(env = ctx.env.id, namespace = %p.name, "namespace created");
    Ok(Json(created))
}

async fn do_update(state: &AppState, ctx: &Ctx, ns: &str, p: &NamespaceDetails) -> ApiResult<NamespaceInfo> {
    ctx.namespace(ns)?;
    let api = Api::<Namespace>::all(ctx.client.clone());
    if p.annotations.is_some() || !p.owner.is_empty() {
        let mut cur = api.get(ns).await.map_err(kube_err)?;
        let old = cur.metadata.annotations.clone().unwrap_or_default();
        let mut ann = p.annotations.clone().unwrap_or_else(|| old.clone());
        let owner = if p.owner.is_empty() { old.get(OWNER_ANNOTATION).cloned() } else { Some(p.owner.clone()) };
        if let Some(o) = owner {
            ann.insert(OWNER_ANNOTATION.into(), o);
        }
        cur.metadata.annotations = Some(ann);
        api.replace(ns, &PostParams::default(), &cur).await.map_err(kube_err)?;
    }
    if let Some(q) = &p.resourcequota {
        apply_quota(state, ctx, ns, q).await?;
    }
    details(state, ctx, ns, true).await
}

/// `PUT /api/kubernetes/{id}/namespaces/{ns}`: annotations, owner and quota.
pub async fn update(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns)): Path<(i64, String)>,
    body: Bytes,
) -> ApiResult<Json<NamespaceInfo>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::KubernetesNamespaceManage).await?;
    let p: NamespaceDetails = parse_kube(&body)?;
    if !p.name.is_empty() && p.name != ns {
        return Err(ApiError::bad_request("A namespace cannot be renamed"));
    }
    Ok(Json(do_update(&state, &ctx, &ns, &p).await?))
}

/// `PUT /api/kubernetes/{id}/namespaces` (deprecated form, name in the body).
pub async fn update_legacy(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<Json<NamespaceInfo>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::KubernetesNamespaceManage).await?;
    let p: NamespaceDetails = parse_kube(&body)?;
    namespace_name(&p.name)?;
    Ok(Json(do_update(&state, &ctx, &p.name, &p).await?))
}

/// `DELETE /api/kubernetes/{id}/namespaces` with a JSON list of names. System
/// namespaces and `default` are refused (nothing is deleted then). Returns the names.
pub async fn delete(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<Json<Vec<String>>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::KubernetesNamespaceManage).await?;
    ctx.cluster()?;
    let names: Vec<String> = serde_json::from_slice(&body).map_err(|e| ApiError::bad_request(e.to_string()))?;
    let ov = overrides(&state, ctx.env.id).await?;
    for n in &names {
        namespace_name(n)?;
        if n == "default" || is_system(n, &ov) {
            return Err(ApiError::bad_request(format!("System namespace {n} cannot be deleted")));
        }
    }
    let api = Api::<Namespace>::all(ctx.client.clone());
    for n in &names {
        match api.delete(n, &Default::default()).await {
            Ok(_) => {}
            Err(kube::Error::Api(s)) if s.code == 404 => {}
            Err(e) => return Err(kube_err(e)),
        }
        state.store().set_namespace_access(ctx.env.id, n, &Default::default()).await?;
        tracing::info!(env = ctx.env.id, namespace = %n, "namespace deleted");
    }
    Ok(Json(names))
}

/// `PUT /api/kubernetes/{id}/namespaces/{ns}/system` with `{"System": bool}`.
pub async fn toggle_system(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns)): Path<(i64, String)>,
    body: Bytes,
) -> ApiResult<StatusCode> {
    let ctx = Ctx::new(&state, &auth, id, Permission::KubernetesNamespaceManage).await?;
    ctx.cluster()?;
    ctx.namespace(&ns)?;
    let p: SystemToggle = parse_kube(&body)?;
    Api::<Namespace>::all(ctx.client.clone()).get(&ns).await.map_err(kube_err)?;
    let mut config = state.store().environment_config(ctx.env.id).await?;
    let obj = config.as_object_mut().ok_or_else(|| ApiError::internal("environment configuration is not an object"))?;
    let entry = obj.entry(SYSTEM_KEY).or_insert_with(|| Value::Object(Map::new()));
    if !entry.is_object() {
        *entry = Value::Object(Map::new());
    }
    if let Some(m) = entry.as_object_mut() {
        if p.system == DEFAULT_SYSTEM.contains(&ns.as_str()) {
            m.remove(&ns);
        } else {
            m.insert(ns.clone(), p.system.into());
        }
    }
    state.store().set_environment_config(ctx.env.id, &config).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/kubernetes/{id}/namespaces/{ns}/resource_quotas`: a ResourceQuotaList.
pub async fn resource_quotas(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns)): Path<(i64, String)>,
) -> ApiResult<Json<Value>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    ctx.namespace(&ns)?;
    let items = quotas(&ctx, Some(&ns)).await?;
    Ok(Json(serde_json::json!({"apiVersion": "v1", "kind": "ResourceQuotaList", "metadata": {}, "items": items})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quantities() {
        for ok in ["1", "500m", "1.5", "512Mi", "2Gi", "1G", "1e3", "100k"] {
            assert!(valid_quantity(ok), "{ok}");
        }
        for bad in ["", "abc", "1 Gi", "-1", "1GiB", "Mi"] {
            assert!(!valid_quantity(bad), "{bad}");
        }
    }

    #[test]
    fn quota_conversion() {
        let q =
            |enabled, cpu: &str, memory: &str| ResourceQuotaInput { enabled, cpu: cpu.into(), memory: memory.into() };
        assert!(quota_for("a", &q(false, "1", "1Gi")).unwrap().is_none());
        let rq = quota_for("a", &q(true, "2", "1Gi")).unwrap().unwrap();
        assert_eq!(rq.metadata.name.as_deref(), Some("crane-rq-a"));
        let hard = rq.spec.unwrap().hard.unwrap();
        assert_eq!(hard.len(), 4);
        assert_eq!(hard["limits.memory"].0, "1Gi");
        assert_eq!(hard["requests.cpu"].0, "2");
        let cpu_only = quota_for("a", &q(true, "500m", "")).unwrap().unwrap().spec.unwrap().hard.unwrap();
        assert_eq!(cpu_only.keys().collect::<Vec<_>>(), ["limits.cpu", "requests.cpu"]);
        assert!(quota_for("a", &q(true, "", "")).is_err());
        assert!(quota_for("a", &q(true, "lots", "")).is_err());
    }

    #[test]
    fn system_flags_and_info() {
        let mut ov = Map::new();
        assert!(is_system("kube-system", &ov) && !is_system("apps", &ov));
        ov.insert("apps".into(), true.into());
        ov.insert("kube-public".into(), false.into());
        assert!(is_system("apps", &ov) && !is_system("kube-public", &ov));
        let ns = Namespace {
            metadata: ObjectMeta {
                name: Some("default".into()),
                uid: Some("u1".into()),
                annotations: Some([(OWNER_ANNOTATION.to_owned(), "ana".to_owned())].into()),
                ..Default::default()
            },
            ..Default::default()
        };
        let quota = quota_for("default", &ResourceQuotaInput { enabled: true, cpu: "1".into(), memory: String::new() })
            .unwrap()
            .unwrap();
        let other = ResourceQuota {
            metadata: ObjectMeta { name: Some("x".into()), namespace: Some("default".into()), ..Default::default() },
            ..Default::default()
        };
        let all = [other, quota];
        let picked = pick_quota("default", &all).unwrap();
        assert_eq!(picked.metadata.name.as_deref(), Some("crane-rq-default"));
        let i = info(&ns, &ov, Some(picked), 2);
        assert_eq!((i.id.as_str(), i.namespace_owner.as_str(), i.is_default, i.is_system), ("u1", "ana", true, false));
        assert_eq!(i.unhealthy_event_count, 2);
        assert!(i.resource_quota.is_some());
    }
}
