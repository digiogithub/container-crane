//! Storage and capacity writes: PVC resize, PersistentVolume delete and reclaim policy,
//! the default StorageClass, and the requests/limits of running applications.

use std::collections::BTreeMap;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use crane_compat::kubernetes::{ApplicationResource, PvcResize, ReclaimPolicyWrite};
use crane_core::rbac::Permission;
use k8s_openapi::api::core::v1::{PersistentVolume, PersistentVolumeClaim, Pod};
use k8s_openapi::api::storage::v1::StorageClass;
use kube::Api;
use kube::api::{ListParams, Patch, PatchParams};
use serde_json::json;

use super::apps::{bytes, millicores};
use super::namespaces::valid_quantity;
use super::{Ctx, kube_err, loose_name, object_name, parse_kube};
use crate::api::auth::Auth;
use crate::api::error::{ApiError, ApiResult};
use crate::state::AppState;

/// Annotation marking the default StorageClass, and its beta predecessor.
const DEFAULT_CLASS: &str = "storageclass.kubernetes.io/is-default-class";
const DEFAULT_CLASS_BETA: &str = "storageclass.beta.kubernetes.io/is-default-class";

/// Checks a resize request: `want` must be a quantity larger than `current`.
pub fn check_grow(current: &str, want: &str) -> ApiResult<()> {
    if !valid_quantity(want) {
        return Err(ApiError::bad_request(format!("Invalid size {want}")));
    }
    if bytes(want) <= bytes(current) {
        return Err(ApiError::bad_request(format!(
            "A volume claim can only grow: {want} is not larger than the current {current}"
        )));
    }
    Ok(())
}

/// `PUT /api/kubernetes/{id}/namespaces/{ns}/persistent_volume_claims/{name}/resize`
/// `{"size": "2Gi"}`: grows the claim; its storage class must allow expansion.
pub async fn resize_pvc(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns, name)): Path<(i64, String, String)>,
    body: Bytes,
) -> ApiResult<Json<PersistentVolumeClaim>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::Create).await?;
    let p: PvcResize = parse_kube(&body)?;
    Ok(Json(grow_claim(&ctx, &ns, &name, p.size.trim()).await?))
}

/// `PUT /api/kubernetes/{id}/persistent_volume_claims/resize` `{"name", "namespace",
/// "newSize"}` (the reference's form of the route above): 204.
pub async fn resize_claim(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<StatusCode> {
    let ctx = Ctx::new(&state, &auth, id, Permission::Create).await?;
    let p: PvcResize = parse_kube(&body)?;
    grow_claim(&ctx, p.namespace.trim(), p.name.trim(), p.size.trim()).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn grow_claim(ctx: &Ctx, ns: &str, name: &str, size: &str) -> ApiResult<PersistentVolumeClaim> {
    ctx.namespace(ns)?;
    object_name(name)?;
    let api = ctx.api::<PersistentVolumeClaim>(Some(ns));
    let pvc = api.get(name).await.map_err(kube_err)?;
    let current = pvc
        .spec
        .as_ref()
        .and_then(|s| s.resources.as_ref())
        .and_then(|r| r.requests.as_ref())
        .and_then(|r| r.get("storage"))
        .map(|q| q.0.clone())
        .unwrap_or_default();
    check_grow(&current, size)?;
    let class = pvc
        .spec
        .as_ref()
        .and_then(|s| s.storage_class_name.clone())
        .filter(|c| !c.is_empty())
        .ok_or_else(|| ApiError::bad_request("The claim has no storage class, so it cannot be expanded"))?;
    let sc = Api::<StorageClass>::all(ctx.client.clone()).get(&class).await.map_err(kube_err)?;
    if sc.allow_volume_expansion != Some(true) {
        return Err(ApiError::bad_request(format!("Storage class {class} does not allow volume expansion")));
    }
    let patch = json!({"spec": {"resources": {"requests": {"storage": size}}}});
    let pvc = api.patch(name, &PatchParams::default(), &Patch::Merge(&patch)).await.map_err(kube_err)?;
    tracing::info!(env = ctx.env.id, namespace = %ns, claim = %name, size, "volume claim resized");
    Ok(pvc)
}

async fn cluster_admin(state: &AppState, auth: &Auth, id: i64) -> ApiResult<Ctx> {
    let ctx = Ctx::new(state, auth, id, Permission::EnvironmentManage).await?;
    ctx.cluster()?;
    Ok(ctx)
}

/// `POST /api/kubernetes/{id}/persistent_volumes/delete` with `["name", ...]`; missing
/// volumes are ignored.
pub async fn delete_pvs(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<StatusCode> {
    let ctx = cluster_admin(&state, &auth, id).await?;
    let names: Vec<String> = serde_json::from_slice(&body).map_err(|e| ApiError::bad_request(e.to_string()))?;
    names.iter().try_for_each(|n| loose_name(n))?;
    let api = Api::<PersistentVolume>::all(ctx.client.clone());
    for n in &names {
        match api.delete(n, &Default::default()).await {
            Ok(_) => {}
            Err(kube::Error::Api(s)) if s.code == 404 => {}
            Err(e) => return Err(kube_err(e)),
        }
        tracing::info!(env = ctx.env.id, volume = %n, "persistent volume deleted");
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /api/kubernetes/{id}/persistent_volumes/{name}/reclaim_policy`
/// `{"reclaimPolicy": "Retain" | "Delete" | "Recycle"}`.
pub async fn reclaim_policy(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, name)): Path<(i64, String)>,
    body: Bytes,
) -> ApiResult<Json<PersistentVolume>> {
    let ctx = cluster_admin(&state, &auth, id).await?;
    let p: ReclaimPolicyWrite = parse_kube(&body)?;
    Ok(Json(set_reclaim(&ctx, &name, &p.reclaimpolicy).await?))
}

/// `PUT /api/kubernetes/{id}/persistent_volumes/reclaim_policy` `{"name",
/// "reclaimPolicy"}` (the reference's form of the route above): 204.
pub async fn reclaim_policy_by_body(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<StatusCode> {
    let ctx = cluster_admin(&state, &auth, id).await?;
    let p: ReclaimPolicyWrite = parse_kube(&body)?;
    set_reclaim(&ctx, p.name.trim(), &p.reclaimpolicy).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn set_reclaim(ctx: &Ctx, name: &str, wanted: &str) -> ApiResult<PersistentVolume> {
    loose_name(name)?;
    let policy = ["Retain", "Delete", "Recycle"]
        .into_iter()
        .find(|v| v.eq_ignore_ascii_case(wanted.trim()))
        .ok_or_else(|| ApiError::bad_request("reclaimPolicy must be Retain, Delete or Recycle"))?;
    let patch = json!({"spec": {"persistentVolumeReclaimPolicy": policy}});
    Api::<PersistentVolume>::all(ctx.client.clone())
        .patch(name, &PatchParams::default(), &Patch::Merge(&patch))
        .await
        .map_err(kube_err)
}

/// `POST /api/kubernetes/{id}/storage_classes/delete` with `["name", ...]` (environment
/// administrators); missing classes are ignored.
pub async fn delete_storage_classes(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<StatusCode> {
    let ctx = cluster_admin(&state, &auth, id).await?;
    let names: Vec<String> = serde_json::from_slice(&body).map_err(|e| ApiError::bad_request(e.to_string()))?;
    names.iter().try_for_each(|n| loose_name(n))?;
    let api = Api::<StorageClass>::all(ctx.client.clone());
    for n in &names {
        match api.delete(n, &Default::default()).await {
            Ok(_) => tracing::info!(env = ctx.env.id, class = %n, "storage class deleted"),
            Err(kube::Error::Api(s)) if s.code == 404 => {}
            Err(e) => return Err(kube_err(e)),
        }
    }
    Ok(StatusCode::NO_CONTENT)
}

fn is_default(sc: &StorageClass) -> bool {
    sc.metadata
        .annotations
        .as_ref()
        .is_some_and(|a| [DEFAULT_CLASS, DEFAULT_CLASS_BETA].iter().any(|k| a.get(*k).is_some_and(|v| v == "true")))
}

/// `PUT /api/kubernetes/{id}/storage_classes/{name}/default`: makes `name` the only
/// default storage class.
pub async fn set_default_storage_class(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, name)): Path<(i64, String)>,
) -> ApiResult<StatusCode> {
    let ctx = cluster_admin(&state, &auth, id).await?;
    object_name(&name)?;
    let api = Api::<StorageClass>::all(ctx.client.clone());
    api.get(&name).await.map_err(kube_err)?;
    for sc in api.list(&ListParams::default()).await.map_err(kube_err)?.items {
        let n = sc.metadata.name.clone().unwrap_or_default();
        if n != name && is_default(&sc) {
            let patch = json!({"metadata": {"annotations": {DEFAULT_CLASS: "false", DEFAULT_CLASS_BETA: null}}});
            api.patch(&n, &PatchParams::default(), &Patch::Merge(&patch)).await.map_err(kube_err)?;
        }
    }
    let patch = json!({"metadata": {"annotations": {DEFAULT_CLASS: "true"}}});
    api.patch(&name, &PatchParams::default(), &Patch::Merge(&patch)).await.map_err(kube_err)?;
    tracing::info!(env = ctx.env.id, class = %name, "default storage class set");
    Ok(StatusCode::NO_CONTENT)
}

/// Sums the container requests and limits of `pods`.
pub fn sum_resources(pods: &[Pod]) -> ApplicationResource {
    let mut r = ApplicationResource::default();
    let (mut cpu_request, mut cpu_limit) = (0i64, 0i64);
    for c in pods.iter().filter_map(|p| p.spec.as_ref()).flat_map(|s| s.containers.iter()) {
        let res = c.resources.as_ref();
        let get = |m: Option<&BTreeMap<String, k8s_openapi::apimachinery::pkg::api::resource::Quantity>>, k: &str| {
            m.and_then(|m| m.get(k)).map(|q| q.0.clone())
        };
        let req = res.and_then(|r| r.requests.as_ref());
        let lim = res.and_then(|r| r.limits.as_ref());
        cpu_request += get(req, "cpu").map(|q| millicores(&q)).unwrap_or(0);
        cpu_limit += get(lim, "cpu").map(|q| millicores(&q)).unwrap_or(0);
        r.memory_request += get(req, "memory").map(|q| bytes(&q)).unwrap_or(0);
        r.memory_limit += get(lim, "memory").map(|q| bytes(&q)).unwrap_or(0);
    }
    // Summed in millicores (exact), reported in cores.
    r.cpu_request = cpu_request as f64 / 1000.0;
    r.cpu_limit = cpu_limit as f64 / 1000.0;
    r
}

/// `GET /api/kubernetes/{id}/metrics/applications_resources?node=`: requests and limits
/// of the running pods the caller can see (optionally on one node).
pub async fn applications_resources(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    Query(q): Query<BTreeMap<String, String>>,
) -> ApiResult<Json<ApplicationResource>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    let mut fields = "status.phase!=Succeeded,status.phase!=Failed".to_owned();
    if let Some(node) = q.get("node").filter(|n| !n.is_empty()) {
        loose_name(node)?;
        fields.push_str(&format!(",spec.nodeName={node}"));
    }
    let pods = ctx.list::<Pod>(None, &ListParams::default().fields(&fields)).await?;
    Ok(Json(sum_resources(&pods)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use k8s_openapi::api::core::v1::{Container, PodSpec, ResourceRequirements};
    use k8s_openapi::apimachinery::pkg::api::resource::Quantity;

    fn pod(req: &[(&str, &str)], lim: &[(&str, &str)]) -> Pod {
        let m =
            |v: &[(&str, &str)]| Some(v.iter().map(|(k, v)| ((*k).to_owned(), Quantity((*v).to_owned()))).collect());
        Pod {
            spec: Some(PodSpec {
                containers: vec![Container {
                    name: "c".into(),
                    resources: Some(ResourceRequirements { requests: m(req), limits: m(lim), ..Default::default() }),
                    ..Default::default()
                }],
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn sums_requests_and_limits() {
        let pods = [
            pod(&[("cpu", "250m"), ("memory", "64Mi")], &[("cpu", "1")]),
            pod(&[("cpu", "0.5")], &[("memory", "1Gi")]),
            Pod::default(),
        ];
        let r = sum_resources(&pods);
        assert_eq!(
            r,
            ApplicationResource { cpu_request: 0.75, cpu_limit: 1.0, memory_request: 64 << 20, memory_limit: 1 << 30 }
        );
        let v = serde_json::to_value(r).unwrap();
        assert_eq!(v["CpuRequest"], 0.75);
        assert_eq!(v["MemoryLimit"], 1 << 30);
    }

    #[test]
    fn resize_only_grows() {
        assert!(check_grow("1Gi", "2Gi").is_ok());
        assert!(check_grow("1Gi", "1024Mi").is_err());
        assert!(check_grow("2Gi", "1Gi").is_err());
        assert!(check_grow("1Gi", "lots").is_err());
        assert!(check_grow("", "1Gi").is_ok());
    }
}
