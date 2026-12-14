//! Second tier of the helper API: deployments (read, scale, rollback, delete),
//! replica sets, jobs and cron jobs, persistent volume claims, persistent volumes and
//! storage classes, pod logs, node capacity for quota forms and metrics-server data.
//! Objects are returned in their Kubernetes shape (camelCase), as the reference does.

use std::collections::BTreeMap;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use crane_core::rbac::Permission;
use k8s_openapi::api::apps::v1::{Deployment, ReplicaSet};
use k8s_openapi::api::batch::v1::{CronJob, Job};
use k8s_openapi::api::core::v1::{Node, PersistentVolume, PersistentVolumeClaim, Pod};
use k8s_openapi::api::storage::v1::StorageClass;
use kube::Api;
use kube::api::{ListParams, LogParams, Patch, PatchParams};
use serde_json::{Value, json};

use crane_compat::kubernetes::{
    CronJob as CronJobDto, Job as JobDto, PersistentVolume as PvDto, PersistentVolumeClaim as PvcDto,
    StorageClass as ScDto,
};

use super::{Ctx, delete_namespaced, kube_err, object_name, parse_namespaced};
use crate::api::auth::Auth;
use crate::api::error::{ApiError, ApiResult};
use crate::state::AppState;

type Q = Query<BTreeMap<String, String>>;

pub(super) fn list_of(kind: &str, items: Value) -> Json<Value> {
    Json(json!({"apiVersion": "v1", "kind": format!("{kind}List"), "metadata": {}, "items": items}))
}

// --- deployments ---------------------------------------------------------------------------

/// `GET /api/kubernetes/{id}/deployments`.
pub async fn deployments(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    let items = ctx.list::<Deployment>(None, &ListParams::default()).await?;
    Ok(list_of("Deployment", json!(items)))
}

/// `GET /api/kubernetes/{id}/namespaces/{ns}/deployments`.
pub async fn ns_deployments(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns)): Path<(i64, String)>,
) -> ApiResult<Json<Value>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    ctx.namespace(&ns)?;
    let items = ctx.list::<Deployment>(Some(&ns), &ListParams::default()).await?;
    Ok(list_of("Deployment", json!(items)))
}

/// `GET /api/kubernetes/{id}/namespaces/{ns}/deployments/{name}`.
pub async fn deployment(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns, name)): Path<(i64, String, String)>,
) -> ApiResult<Json<Deployment>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    ctx.namespace(&ns)?;
    object_name(&name)?;
    Ok(Json(ctx.api::<Deployment>(Some(&ns)).get(&name).await.map_err(kube_err)?))
}

/// `DELETE /api/kubernetes/{id}/namespaces/{ns}/deployments/{name}`.
pub async fn delete_deployment(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns, name)): Path<(i64, String, String)>,
) -> ApiResult<StatusCode> {
    let ctx = Ctx::new(&state, &auth, id, Permission::Delete).await?;
    ctx.namespace(&ns)?;
    object_name(&name)?;
    ctx.api::<Deployment>(Some(&ns)).delete(&name, &Default::default()).await.map_err(kube_err)?;
    Ok(StatusCode::NO_CONTENT)
}

fn replicas_of(body: &[u8]) -> ApiResult<i32> {
    let v: Value = crane_compat::input::parse(body).map_err(|e| ApiError::bad_request(e.to_string()))?;
    let r = v.get("replicas").and_then(Value::as_i64).ok_or_else(|| ApiError::bad_request("replicas is required"))?;
    i32::try_from(r).ok().filter(|r| *r >= 0).ok_or_else(|| ApiError::bad_request("replicas must be >= 0"))
}

/// `PUT /api/kubernetes/{id}/namespaces/{ns}/deployments/{name}/scale` `{"replicas": n}`.
pub async fn scale_deployment(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns, name)): Path<(i64, String, String)>,
    body: Bytes,
) -> ApiResult<Json<Deployment>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::Operate).await?;
    ctx.namespace(&ns)?;
    object_name(&name)?;
    let replicas = replicas_of(&body)?;
    let api = ctx.api::<Deployment>(Some(&ns));
    let patch = json!({"spec": {"replicas": replicas}});
    let d = api.patch(&name, &PatchParams::default(), &Patch::Merge(&patch)).await.map_err(kube_err)?;
    Ok(Json(d))
}

const REVISION: &str = "deployment.kubernetes.io/revision";

fn revision(rs: &ReplicaSet) -> i64 {
    rs.metadata.annotations.as_ref().and_then(|a| a.get(REVISION)).and_then(|r| r.parse().ok()).unwrap_or(0)
}

/// The replica set to roll back to: `want`, or the newest one older than `current`.
fn rollback_target(sets: &[ReplicaSet], current: i64, want: Option<i64>) -> Option<&ReplicaSet> {
    match want {
        Some(w) => sets.iter().find(|r| revision(r) == w),
        None => sets.iter().filter(|r| revision(r) < current).max_by_key(|r| revision(r)),
    }
}

/// `POST /api/kubernetes/{id}/namespaces/{ns}/deployments/{name}/rollback?revision=`:
/// puts back the pod template of an earlier revision (default: the previous one), as
/// `kubectl rollout undo` does.
pub async fn rollback_deployment(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns, name)): Path<(i64, String, String)>,
    Query(q): Q,
    body: Bytes,
) -> ApiResult<Json<Deployment>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::Operate).await?;
    ctx.namespace(&ns)?;
    object_name(&name)?;
    // `{"revision": n}` (the reference's body) or `?revision=n`; 0 or none: the previous one.
    let from_body = if body.iter().all(u8::is_ascii_whitespace) {
        None
    } else {
        let v: Value = crane_compat::input::parse(&body).map_err(|e| ApiError::bad_request(e.to_string()))?;
        match &v["revision"] {
            Value::Null => None,
            r => Some(r.as_i64().ok_or_else(|| ApiError::bad_request("revision must be a number"))?),
        }
    };
    let want = match (from_body, q.get("revision").filter(|r| !r.is_empty())) {
        (Some(r), _) => Some(r),
        (None, Some(r)) => Some(r.parse::<i64>().map_err(|_| ApiError::bad_request("revision must be a number"))?),
        (None, None) => None,
    }
    .filter(|r| *r != 0);
    let api = ctx.api::<Deployment>(Some(&ns));
    let mut d = api.get(&name).await.map_err(kube_err)?;
    let uid = d.metadata.uid.clone().unwrap_or_default();
    let current: i64 =
        d.metadata.annotations.as_ref().and_then(|a| a.get(REVISION)).and_then(|r| r.parse().ok()).unwrap_or(0);
    let sets: Vec<ReplicaSet> = ctx
        .api::<ReplicaSet>(Some(&ns))
        .list(&ListParams::default())
        .await
        .map_err(kube_err)?
        .items
        .into_iter()
        .filter(|r| r.metadata.owner_references.iter().flatten().any(|o| o.uid == uid))
        .collect();
    let target = rollback_target(&sets, current, want)
        .ok_or_else(|| ApiError::bad_request("No earlier revision to roll back to"))?;
    let mut template = target.spec.as_ref().and_then(|s| s.template.clone()).unwrap_or_default();
    if let Some(l) = template.metadata.as_mut().and_then(|m| m.labels.as_mut()) {
        l.remove("pod-template-hash");
    }
    // Replace (not merge) so fields added since that revision go away; the resource
    // version makes a concurrent change fail with 409 instead of being lost.
    if let Some(spec) = d.spec.as_mut() {
        spec.template = template;
    }
    let d = api.replace(&name, &Default::default(), &d).await.map_err(kube_err)?;
    Ok(Json(d))
}

/// `GET /api/kubernetes/{id}/namespaces/{ns}/replicasets`.
pub async fn ns_replica_sets(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns)): Path<(i64, String)>,
) -> ApiResult<Json<Value>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    ctx.namespace(&ns)?;
    let items = ctx.list::<ReplicaSet>(Some(&ns), &ListParams::default()).await?;
    Ok(list_of("ReplicaSet", json!(items)))
}

// --- pod logs --------------------------------------------------------------------------------

/// `GET /api/kubernetes/{id}/namespaces/{ns}/pods/{name}/log?container=&tailLines=&previous=&sinceSeconds=&timestamps=`:
/// plain text.
pub async fn pod_log(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns, name)): Path<(i64, String, String)>,
    Query(q): Q,
) -> ApiResult<String> {
    let ctx = Ctx::new(&state, &auth, id, Permission::Logs).await?;
    ctx.namespace(&ns)?;
    object_name(&name)?;
    let num = |k: &str| -> ApiResult<Option<i64>> {
        q.get(k)
            .filter(|v| !v.is_empty())
            .map(|v| v.parse().map_err(|_| ApiError::bad_request(format!("{k} must be a number"))))
            .transpose()
    };
    let lp = LogParams {
        container: q.get("container").filter(|c| !c.is_empty()).cloned(),
        tail_lines: num("tailLines")?.or(Some(1000)),
        since_seconds: num("sinceSeconds")?,
        previous: q.get("previous").is_some_and(|v| v == "true"),
        timestamps: q.get("timestamps").is_some_and(|v| v == "true"),
        ..Default::default()
    };
    ctx.api::<Pod>(Some(&ns)).logs(&name, &lp).await.map_err(kube_err)
}

// --- jobs and cron jobs -------------------------------------------------------------------

/// `GET /api/kubernetes/{id}/jobs` (`namespace` optional; jobs created by cron jobs only
/// with `includeCronJobChildren=true`).
pub async fn jobs(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    Query(q): Q,
) -> ApiResult<Json<Vec<JobDto>>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    let ns = q.get("namespace").filter(|n| !n.is_empty()).map(String::as_str);
    if let Some(n) = ns {
        ctx.namespace(n)?;
    }
    let with_children = super::flag(&q, "includeCronJobChildren");
    let view = JobView::load(&state, &ctx, ns).await?;
    Ok(Json(view.jobs.iter().filter(|j| with_children || cron_owner(j).is_none()).map(|j| view.dto(j)).collect()))
}

/// Jobs and their pods in one or all namespaces, with the system-namespace overrides.
struct JobView {
    jobs: Vec<Job>,
    pods: Vec<Pod>,
    system: serde_json::Map<String, Value>,
    now: k8s_openapi::jiff::Timestamp,
}

impl JobView {
    async fn load(state: &AppState, ctx: &Ctx, ns: Option<&str>) -> ApiResult<Self> {
        let jobs = ctx.list::<Job>(ns, &ListParams::default()).await?;
        let pods = ctx.list::<Pod>(ns, &ListParams::default().labels("job-name")).await?;
        let system = super::namespaces::overrides(state, ctx.env.id).await?;
        Ok(Self { jobs, pods, system, now: k8s_openapi::jiff::Timestamp::now() })
    }

    fn dto(&self, j: &Job) -> JobDto {
        let ns = j.metadata.namespace.clone().unwrap_or_default();
        let name = j.metadata.name.clone().unwrap_or_default();
        let spec = j.spec.as_ref();
        let container = spec.and_then(|s| s.template.spec.as_ref()).and_then(|p| p.containers.first());
        let status = j.status.as_ref();
        let condition = |t: &str| {
            status
                .and_then(|s| s.conditions.as_ref())
                .and_then(|c| c.iter().find(|c| c.type_ == t && c.status == "True"))
        };
        let failed = condition("Failed");
        let state = if failed.is_some() {
            "Failed"
        } else if condition("Complete").is_some() {
            "Succeeded"
        } else if status.and_then(|s| s.active).unwrap_or(0) > 0 {
            "Running"
        } else {
            "Pending"
        };
        let start = status.and_then(|s| s.start_time.as_ref()).map(|t| t.0);
        let finish = status
            .and_then(|s| s.completion_time.as_ref())
            .map(|t| t.0)
            .or_else(|| failed.and_then(|c| c.last_transition_time.as_ref()).map(|t| t.0));
        let duration = start.map(|s| duration_text(finish.unwrap_or(self.now).duration_since(s))).unwrap_or_default();
        let uid = j.metadata.uid.as_deref();
        let pod_name = self
            .pods
            .iter()
            .filter(|p| p.metadata.namespace.as_deref() == Some(ns.as_str()))
            .filter(|p| p.metadata.owner_references.iter().flatten().any(|o| Some(o.uid.as_str()) == uid))
            .max_by_key(|p| p.metadata.creation_timestamp.as_ref().map(|t| t.0))
            .and_then(|p| p.metadata.name.clone())
            .unwrap_or_default();
        JobDto {
            id: uid.unwrap_or_default().to_owned(),
            is_system: super::namespaces::is_system(&ns, &self.system),
            name,
            namespace: ns,
            command: container.map(command_text).unwrap_or_default(),
            container: container.and_then(|c| serde_json::to_value(c).ok()).unwrap_or_default(),
            backoff_limit: spec.and_then(|s| s.backoff_limit).unwrap_or(6),
            completions: spec.and_then(|s| s.completions).unwrap_or(1),
            status: state.into(),
            failed_reason: failed.and_then(|c| c.message.clone()).unwrap_or_default(),
            start_time: start.map(|t| t.to_string()).unwrap_or_default(),
            finish_time: finish.map(|t| t.to_string()).unwrap_or_default(),
            duration,
            pod_name,
        }
    }
}

/// Name of the cron job that created `j`, if any.
fn cron_owner(j: &Job) -> Option<&str> {
    j.metadata.owner_references.iter().flatten().find(|o| o.kind == "CronJob").map(|o| o.uid.as_str())
}

fn command_text(c: &k8s_openapi::api::core::v1::Container) -> String {
    c.command.iter().chain(c.args.iter()).flatten().map(String::as_str).collect::<Vec<_>>().join(" ")
}

/// `1h2m3s`, `4m0s`, `12s` (whole seconds, never negative).
fn duration_text(d: k8s_openapi::jiff::SignedDuration) -> String {
    let s = d.as_secs().max(0);
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    match (h, m) {
        (0, 0) => format!("{s}s"),
        (0, _) => format!("{m}m{s}s"),
        _ => format!("{h}h{m}m{s}s"),
    }
}

/// `POST /api/kubernetes/{id}/jobs/delete` `{"<namespace>": ["name"]}`.
pub async fn delete_jobs(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<StatusCode> {
    let ctx = Ctx::new(&state, &auth, id, Permission::Delete).await?;
    let items = parse_namespaced(&ctx, &body)?;
    delete_with_pods::<Job>(&ctx, &items).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Jobs leave their pods behind with the default (orphan) deletion: delete in background.
async fn delete_with_pods<K>(ctx: &Ctx, items: &super::NamespacedNames) -> ApiResult<()>
where
    K: kube::Resource<Scope = k8s_openapi::NamespaceResourceScope, DynamicType = ()>
        + Clone
        + serde::de::DeserializeOwned
        + std::fmt::Debug,
{
    let dp = kube::api::DeleteParams::background();
    for (ns, names) in items {
        let api = ctx.api::<K>(Some(ns));
        for n in names {
            match api.delete(n, &dp).await {
                Ok(_) => {}
                Err(kube::Error::Api(s)) if s.code == 404 => {}
                Err(e) => return Err(kube_err(e)),
            }
        }
    }
    Ok(())
}

/// `GET /api/kubernetes/{id}/cron_jobs` (`namespace` optional), each with its jobs.
pub async fn cron_jobs(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    Query(q): Q,
) -> ApiResult<Json<Vec<CronJobDto>>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    let ns = q.get("namespace").filter(|n| !n.is_empty()).map(String::as_str);
    if let Some(n) = ns {
        ctx.namespace(n)?;
    }
    let crons = ctx.list::<CronJob>(ns, &ListParams::default()).await?;
    let view = JobView::load(&state, &ctx, ns).await?;
    Ok(Json(
        crons
            .iter()
            .map(|c| {
                let cns = c.metadata.namespace.clone().unwrap_or_default();
                let uid = c.metadata.uid.as_deref();
                let spec = c.spec.as_ref();
                let container = spec
                    .and_then(|s| s.job_template.spec.as_ref())
                    .and_then(|j| j.template.spec.as_ref())
                    .and_then(|p| p.containers.first());
                CronJobDto {
                    id: uid.unwrap_or_default().to_owned(),
                    name: c.metadata.name.clone().unwrap_or_default(),
                    is_system: super::namespaces::is_system(&cns, &view.system),
                    command: container.map(command_text).unwrap_or_default(),
                    schedule: spec.map(|s| s.schedule.clone()).unwrap_or_default(),
                    suspend: spec.and_then(|s| s.suspend).unwrap_or(false),
                    timezone: spec.and_then(|s| s.time_zone.clone()).unwrap_or_default(),
                    jobs: view
                        .jobs
                        .iter()
                        .filter(|j| uid.is_some() && cron_owner(j) == uid)
                        .map(|j| view.dto(j))
                        .collect(),
                    namespace: cns,
                }
            })
            .collect(),
    ))
}

/// `POST /api/kubernetes/{id}/cron_jobs/delete`.
pub async fn delete_cron_jobs(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<StatusCode> {
    let ctx = Ctx::new(&state, &auth, id, Permission::Delete).await?;
    let items = parse_namespaced(&ctx, &body)?;
    delete_with_pods::<CronJob>(&ctx, &items).await?;
    Ok(StatusCode::NO_CONTENT)
}

// --- storage ------------------------------------------------------------------------------

/// `GET /api/kubernetes/{id}/persistent_volume_claims`.
pub async fn pvcs(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<Json<Vec<PvcDto>>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    Ok(Json(super::workloads::claim_list(&ctx, None).await?))
}

/// `GET /api/kubernetes/{id}/namespaces/{ns}/persistent_volume_claims`.
pub async fn ns_pvcs(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns)): Path<(i64, String)>,
) -> ApiResult<Json<Vec<PvcDto>>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    ctx.namespace(&ns)?;
    Ok(Json(super::workloads::claim_list(&ctx, Some(&ns)).await?))
}

/// `POST /api/kubernetes/{id}/persistent_volume_claims/delete`.
pub async fn delete_pvcs(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<StatusCode> {
    let ctx = Ctx::new(&state, &auth, id, Permission::Delete).await?;
    let items = parse_namespaced(&ctx, &body)?;
    delete_namespaced::<PersistentVolumeClaim>(&ctx, &items).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/kubernetes/{id}/persistent_volumes` (cluster-wide: environment administrators).
pub async fn pvs(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<Json<Vec<PvDto>>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    ctx.cluster()?;
    let items =
        Api::<PersistentVolume>::all(ctx.client.clone()).list(&ListParams::default()).await.map_err(kube_err)?;
    Ok(Json(items.items.iter().map(super::workloads::pv_dto).collect()))
}

/// `GET /api/kubernetes/{id}/storage_classes` (readable by everyone with access, like
/// ingress classes: volume forms need them).
pub async fn storage_classes(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> ApiResult<Json<Vec<ScDto>>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    let items = Api::<StorageClass>::all(ctx.client.clone()).list(&ListParams::default()).await.map_err(kube_err)?;
    Ok(Json(items.items.iter().map(super::workloads::storage_class_dto).collect()))
}

// --- capacity -----------------------------------------------------------------------------

/// CPU in millicores from a Kubernetes quantity (`500m`, `2`, `1.5`).
pub(super) fn millicores(q: &str) -> i64 {
    match q.strip_suffix('m') {
        Some(m) => m.parse().unwrap_or(0),
        None => q.parse::<f64>().map(|c| (c * 1000.0).round() as i64).unwrap_or(0),
    }
}

/// Memory in bytes from a Kubernetes quantity (`128Mi`, `1G`, `1000`).
pub(super) fn bytes(q: &str) -> i64 {
    const UNITS: [(&str, f64); 12] = [
        ("Ki", 1024.0),
        ("Mi", 1_048_576.0),
        ("Gi", 1_073_741_824.0),
        ("Ti", 1_099_511_627_776.0),
        ("Pi", 1_125_899_906_842_624.0),
        ("Ei", 1_152_921_504_606_846_976.0),
        ("k", 1e3),
        ("M", 1e6),
        ("G", 1e9),
        ("T", 1e12),
        ("P", 1e15),
        ("E", 1e18),
    ];
    for (u, m) in UNITS {
        if let Some(n) = q.strip_suffix(u) {
            return n.parse::<f64>().map(|v| (v * m) as i64).unwrap_or(0);
        }
    }
    q.parse::<f64>().map(|v| v as i64).unwrap_or(0)
}

/// Free CPU (millicores) and memory (bytes) per node: allocatable minus the requests of
/// the pods running there.
async fn free_by_node(ctx: &Ctx) -> ApiResult<BTreeMap<String, (i64, i64)>> {
    let nodes = Api::<Node>::all(ctx.client.clone()).list(&ListParams::default()).await.map_err(kube_err)?;
    let pods = Api::<Pod>::all(ctx.client.clone())
        .list(&ListParams::default().fields("status.phase!=Succeeded,status.phase!=Failed"))
        .await
        .map_err(kube_err)?;
    let mut out = BTreeMap::new();
    for n in nodes.items {
        let name = n.metadata.name.clone().unwrap_or_default();
        let alloc = n.status.as_ref().and_then(|s| s.allocatable.as_ref());
        let cpu = alloc.and_then(|a| a.get("cpu")).map(|q| millicores(&q.0)).unwrap_or(0);
        let mem = alloc.and_then(|a| a.get("memory")).map(|q| bytes(&q.0)).unwrap_or(0);
        out.insert(name, (cpu, mem));
    }
    for p in pods.items {
        let Some(node) = p.spec.as_ref().and_then(|s| s.node_name.clone()) else { continue };
        let Some(free) = out.get_mut(&node) else { continue };
        for c in p.spec.iter().flat_map(|s| s.containers.iter()) {
            let req = c.resources.as_ref().and_then(|r| r.requests.as_ref());
            free.0 -= req.and_then(|r| r.get("cpu")).map(|q| millicores(&q.0)).unwrap_or(0);
            free.1 -= req.and_then(|r| r.get("memory")).map(|q| bytes(&q.0)).unwrap_or(0);
        }
    }
    Ok(out)
}

/// `GET /api/kubernetes/{id}/nodes_limits`: `{"<node>": {"CPU": millicores, "Memory": bytes}}`
/// still requestable on each node.
pub async fn nodes_limits(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    let free = free_by_node(&ctx).await?;
    Ok(Json(json!(
        free.into_iter()
            .map(|(n, (c, m))| (n, json!({"CPU": c.max(0), "Memory": m.max(0)})))
            .collect::<BTreeMap<_, _>>()
    )))
}

/// `GET /api/kubernetes/{id}/max_resource_limits`: the most CPU and memory a single pod
/// could still request (the best node), for the quota and application forms.
pub async fn max_resource_limits(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    let free = free_by_node(&ctx).await?;
    let cpu = free.values().map(|f| f.0).max().unwrap_or(0).max(0);
    let mem = free.values().map(|f| f.1).max().unwrap_or(0).max(0);
    Ok(Json(json!({"CPU": cpu, "Memory": mem})))
}

// --- metrics ------------------------------------------------------------------------------

/// GET on the metrics API (`metrics.k8s.io/v1beta1`); 404 when metrics-server is absent.
async fn metrics(ctx: &Ctx, path: &str) -> ApiResult<Json<Value>> {
    let req = axum::http::Request::get(format!("/apis/metrics.k8s.io/v1beta1{path}"))
        .body(Vec::new())
        .map_err(ApiError::internal)?;
    let v: Value = ctx.client.request(req).await.map_err(|e| match e {
        kube::Error::Api(s) if s.code == 404 => {
            ApiError::not_found("Metrics are not available (is metrics-server installed?)")
        }
        e => kube_err(e),
    })?;
    Ok(Json(v))
}

/// `GET /api/kubernetes/{id}/metrics/nodes` (environment administrators).
pub async fn metrics_nodes(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    ctx.cluster()?;
    metrics(&ctx, "/nodes").await
}

/// `GET /api/kubernetes/{id}/metrics/nodes/{name}`.
pub async fn metrics_node(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, name)): Path<(i64, String)>,
) -> ApiResult<Json<Value>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    ctx.cluster()?;
    object_name(&name)?;
    metrics(&ctx, &format!("/nodes/{name}")).await
}

/// `GET /api/kubernetes/{id}/metrics/pods/namespace/{ns}`.
pub async fn metrics_pods(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns)): Path<(i64, String)>,
) -> ApiResult<Json<Value>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    ctx.namespace(&ns)?;
    metrics(&ctx, &format!("/namespaces/{ns}/pods")).await
}

/// `GET /api/kubernetes/{id}/metrics/pods/{ns}/{name}`.
pub async fn metrics_pod(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns, name)): Path<(i64, String, String)>,
) -> ApiResult<Json<Value>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    ctx.namespace(&ns)?;
    object_name(&name)?;
    metrics(&ctx, &format!("/namespaces/{ns}/pods/{name}")).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;

    #[test]
    fn quantities() {
        assert_eq!(millicores("500m"), 500);
        assert_eq!(millicores("2"), 2000);
        assert_eq!(millicores("1.5"), 1500);
        assert_eq!(bytes("128Mi"), 134_217_728);
        assert_eq!(bytes("1G"), 1_000_000_000);
        assert_eq!(bytes("1000"), 1000);
        assert_eq!(bytes("junk"), 0);
    }

    fn rs(rev: i64) -> ReplicaSet {
        ReplicaSet {
            metadata: ObjectMeta {
                annotations: Some([(REVISION.to_owned(), rev.to_string())].into()),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn rollback_picks_previous_or_requested() {
        let sets = [rs(1), rs(3), rs(2)];
        assert_eq!(rollback_target(&sets, 3, None).map(revision), Some(2));
        assert_eq!(rollback_target(&sets, 3, Some(1)).map(revision), Some(1));
        assert!(rollback_target(&sets, 1, None).is_none());
        assert!(rollback_target(&sets, 3, Some(9)).is_none());
    }
}
