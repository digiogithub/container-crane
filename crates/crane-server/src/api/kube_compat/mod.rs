//! Compatible Kubernetes helper API: `/api/kubernetes/{id}/...`.
//!
//! These endpoints summarise and edit Kubernetes objects in the shapes the reference
//! UI, scripts and the Terraform provider expect (see `docs/api-coverage.md`). They use
//! the environment's own client and apply the same authorization as the raw proxy
//! (`environments::kubernetes_proxy`): a permission per call, and users whose roles are
//! all namespace-scoped (ADR 0007) only see and act in their granted namespaces plus
//! `default`; cluster-scoped objects other than harmless ones (nodes, ingress classes)
//! are refused to them.

mod apps;
mod cluster;
mod config;
mod deploy_write;
mod describe;
mod ingress_ctl;
mod manifests;
mod namespaces;
mod network;
mod overcommit;
mod rbac;
mod storage;
mod workloads;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;

use axum::Router;
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use crane_compat::kubernetes::StringMap;
use crane_core::model::Environment;
use crane_core::rbac::{Access, Permission};
use k8s_openapi::NamespaceResourceScope;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::{ObjectMeta, Time};
use kube::Api;
use kube::api::ListParams;
use serde::de::DeserializeOwned;

use super::auth::Auth;
use super::environments::access;
use super::error::{ApiError, ApiResult};
use crate::state::AppState;

/// Routes of the helper API.
pub fn routes() -> Router<AppState> {
    const B: &str = "/api/kubernetes/{id}";
    let r = |p: &str| format!("{B}{p}");
    Router::new()
        .route(&r("/version"), get(cluster::version))
        .route(&r("/rbac_enabled"), get(cluster::rbac_enabled))
        .route(&r("/dashboard"), get(cluster::dashboard))
        .route(&r("/nodes"), get(cluster::nodes))
        .route(&r("/nodes/{name}/drain"), post(cluster::drain))
        .route(
            &r("/namespaces"),
            get(namespaces::list).post(namespaces::create).put(namespaces::update_legacy).delete(namespaces::delete),
        )
        .route(&r("/namespaces/count"), get(namespaces::count))
        .route(&r("/namespaces/{ns}"), get(namespaces::get_one).put(namespaces::update))
        .route(&r("/namespaces/{ns}/system"), put(namespaces::toggle_system))
        .route(&r("/namespaces/{ns}/resource_quotas"), get(namespaces::resource_quotas))
        .route(&r("/configmaps"), get(config::list_configmaps))
        .route(&r("/configmaps/count"), get(config::count_configmaps))
        .route(&r("/namespaces/{ns}/configmaps"), get(config::list_ns_configmaps).post(config::create_configmap))
        .route(
            &r("/namespaces/{ns}/configmaps/{name}"),
            get(config::get_configmap).put(config::update_configmap).delete(config::delete_configmap),
        )
        .route(&r("/secrets"), get(config::list_secrets))
        .route(&r("/secrets/count"), get(config::count_secrets))
        .route(&r("/namespaces/{ns}/secrets"), get(config::list_ns_secrets).post(config::create_secret))
        .route(
            &r("/namespaces/{ns}/secrets/{name}"),
            get(config::get_secret).put(config::update_secret).delete(config::delete_secret),
        )
        .route(&r("/services"), get(network::list_services))
        .route(&r("/services/count"), get(network::count_services))
        .route(&r("/services/delete"), post(network::delete_services))
        .route(
            &r("/namespaces/{ns}/services"),
            get(network::list_ns_services).post(network::create_service).put(network::update_service),
        )
        .route(&r("/ingresses"), get(network::list_ingresses))
        .route(&r("/ingresses/count"), get(network::count_ingresses))
        .route(&r("/ingresses/delete"), post(network::delete_ingresses))
        .route(
            &r("/namespaces/{ns}/ingresses"),
            get(network::list_ns_ingresses).post(network::create_ingress).put(network::update_ingress),
        )
        .route(&r("/namespaces/{ns}/ingresses/{name}"), get(network::get_ingress))
        .route(&r("/ingressclasses"), get(network::ingress_classes))
        .route(&r("/applications"), get(workloads::applications))
        .route(&r("/applications/count"), get(workloads::count_applications))
        .route(&r("/pods"), get(workloads::pods))
        .route(&r("/namespaces/{ns}/pods"), get(workloads::ns_pods))
        .route(&r("/namespaces/{ns}/pods/{name}"), axum::routing::delete(workloads::delete_pod))
        .route(&r("/events"), get(workloads::events))
        .route(&r("/namespaces/{ns}/events"), get(workloads::ns_events))
        .route(&r("/volumes"), get(workloads::volumes))
        .route(&r("/volumes/count"), get(workloads::count_volumes))
        .route(&r("/volumes/{ns}/{name}"), get(workloads::volume))
        .route(&r("/namespaces/{ns}/volumes"), get(workloads::ns_volumes))
        .route(&r("/deployments"), get(apps::deployments))
        .route(&r("/namespaces/{ns}/deployments"), get(apps::ns_deployments).post(deploy_write::create))
        .route(
            &r("/namespaces/{ns}/deployments/{name}"),
            get(apps::deployment)
                .delete(apps::delete_deployment)
                .put(deploy_write::update)
                .patch(deploy_write::annotate),
        )
        .route(&r("/namespaces/{ns}/deployments/{name}/scale"), put(apps::scale_deployment))
        .route(&r("/namespaces/{ns}/deployments/{name}/rollback"), post(apps::rollback_deployment))
        .route(&r("/namespaces/{ns}/replicasets"), get(apps::ns_replica_sets))
        .route(&r("/namespaces/{ns}/pods/{name}/log"), get(apps::pod_log))
        .route(&r("/jobs"), get(apps::jobs))
        .route(&r("/jobs/delete"), post(apps::delete_jobs))
        .route(&r("/cron_jobs"), get(apps::cron_jobs))
        .route(&r("/cron_jobs/delete"), post(apps::delete_cron_jobs))
        .route(&r("/persistent_volume_claims"), get(apps::pvcs))
        .route(&r("/persistent_volume_claims/delete"), post(apps::delete_pvcs))
        .route(&r("/namespaces/{ns}/persistent_volume_claims"), get(apps::ns_pvcs).post(deploy_write::create_claim))
        .route(&r("/persistent_volumes"), get(apps::pvs))
        .route(&r("/storage_classes"), get(apps::storage_classes))
        .route(&r("/storage_classes/{name}"), get(workloads::storage_class))
        .route(&r("/persistent_volumes/{name}"), get(workloads::persistent_volume))
        .route(&r("/namespaces/{ns}/persistent_volume_claims/{name}"), get(workloads::claim))
        .route(&r("/nodes_limits"), get(apps::nodes_limits))
        .route(&r("/max_resource_limits"), get(apps::max_resource_limits))
        .route(&r("/metrics/nodes"), get(apps::metrics_nodes))
        .route(&r("/metrics/nodes/{name}"), get(apps::metrics_node))
        .route(&r("/metrics/pods/namespace/{ns}"), get(apps::metrics_pods))
        .route(&r("/metrics/pods/{ns}/{name}"), get(apps::metrics_pod))
        .route(&r("/clusterroles"), get(rbac::cluster_roles))
        .route(&r("/clusterrolebindings"), get(rbac::cluster_role_bindings))
        .route(&r("/roles"), get(rbac::roles))
        .route(&r("/rolebindings"), get(rbac::role_bindings))
        .route(&r("/serviceaccounts"), get(rbac::service_accounts))
        .route(&r("/cluster_roles/delete"), post(rbac::delete_cluster_roles))
        .route(&r("/cluster_role_bindings/delete"), post(rbac::delete_cluster_role_bindings))
        .route(&r("/roles/delete"), post(rbac::delete_roles))
        .route(&r("/role_bindings/delete"), post(rbac::delete_role_bindings))
        .route(&r("/service_accounts/delete"), post(rbac::delete_service_accounts))
        .route(&r("/namespaces/{ns}/service_accounts/{name}"), get(rbac::service_account))
        .route(
            &r("/namespaces/{ns}/service_accounts/{name}/image_pull_secrets"),
            get(rbac::image_pull_secrets).put(rbac::set_image_pull_secrets),
        )
        .route(&r("/ingresscontrollers"), get(ingress_ctl::list).put(ingress_ctl::update))
        .route(&r("/namespaces/{ns}/ingresscontrollers"), get(ingress_ctl::list_ns).put(ingress_ctl::update_ns))
        .route(&r("/resource_overcommit"), get(overcommit::get).put(overcommit::put))
        .route(&r("/describe"), get(describe::describe))
        .route(&r("/manifests/dry_run"), post(manifests::dry_run))
        .route(&r("/metrics/applications_resources"), get(storage::applications_resources))
        .route(&r("/namespaces/{ns}/persistent_volume_claims/{name}/resize"), put(storage::resize_pvc))
        .route(&r("/persistent_volumes/delete"), post(storage::delete_pvs))
        .route(&r("/persistent_volumes/reclaim_policy"), put(storage::reclaim_policy_by_body))
        .route(&r("/persistent_volume_claims/resize"), put(storage::resize_claim))
        .route(&r("/storage_classes/delete"), post(storage::delete_storage_classes))
        .route(&r("/persistent_volumes/{name}/reclaim_policy"), put(storage::reclaim_policy))
        .route(&r("/storage_classes/{name}/default"), put(storage::set_default_storage_class))
}

/// Who is calling, on which environment, with which client.
pub(super) struct Ctx {
    pub env: Environment,
    pub acc: Access,
    pub client: kube::Client,
    /// Namespaces a namespace-restricted user may use; `None` means all.
    pub allowed: Option<BTreeSet<String>>,
}

impl Ctx {
    /// Loads a Kubernetes environment and checks the caller holds `p` in it.
    pub async fn new(state: &AppState, auth: &Auth, id: i64, p: Permission) -> ApiResult<Self> {
        let env = state.store().environment(id).await?;
        if !env.kind.is_kubernetes() {
            return Err(ApiError::bad_request("Not a Kubernetes environment"));
        }
        let acc = access(state, auth, &env).await?;
        if !acc.has_any() {
            return Err(ApiError::forbidden("No access to this environment"));
        }
        if !acc.allows(p) {
            return Err(ApiError::forbidden(format!("Missing permission {}", p.as_str())));
        }
        let allowed = if !acc.admin && acc.namespace_restricted {
            let mut a = state.store().namespaces_for(env.id, auth.user.id, &auth.principal.teams).await?;
            a.insert("default".to_owned());
            Some(a)
        } else {
            None
        };
        let client = state.kube_client(&env).await.map_err(|e| {
            ApiError::new(StatusCode::BAD_GATEWAY, "Unable to reach the Kubernetes environment", e.to_string())
        })?;
        Ok(Self { env, acc, client, allowed })
    }

    /// Refuses namespace-restricted users.
    pub fn cluster(&self) -> ApiResult<()> {
        if self.allowed.is_some() {
            return Err(ApiError::forbidden("Cluster-wide access is limited to environment administrators"));
        }
        Ok(())
    }

    /// Validates `ns` and checks the caller may use it.
    pub fn namespace(&self, ns: &str) -> ApiResult<()> {
        if !crane_kube::exec::valid_name(ns, 63) || ns.contains('.') {
            return Err(ApiError::bad_request("Invalid namespace name"));
        }
        if !self.sees(ns) {
            return Err(ApiError::forbidden(format!("No access to namespace {ns}")));
        }
        Ok(())
    }

    pub fn sees(&self, ns: &str) -> bool {
        self.allowed.as_ref().is_none_or(|a| a.contains(ns))
    }

    /// Typed API for a namespace (`None`: all namespaces).
    pub fn api<K>(&self, ns: Option<&str>) -> Api<K>
    where
        K: kube::Resource<Scope = NamespaceResourceScope, DynamicType = ()>,
    {
        match ns {
            Some(n) => Api::namespaced(self.client.clone(), n),
            None => Api::all(self.client.clone()),
        }
    }

    /// Lists a namespaced kind in `ns` (or everywhere), keeping what the caller may see.
    pub async fn list<K>(&self, ns: Option<&str>, lp: &ListParams) -> ApiResult<Vec<K>>
    where
        K: kube::Resource<Scope = NamespaceResourceScope, DynamicType = ()> + Clone + DeserializeOwned + Debug,
    {
        let items = self.api::<K>(ns).list(lp).await.map_err(kube_err)?.items;
        Ok(items.into_iter().filter(|o| self.sees(o.meta().namespace.as_deref().unwrap_or_default())).collect())
    }
}

/// Maps a Kubernetes client error to an API error.
pub(super) fn kube_err(e: kube::Error) -> ApiError {
    match e {
        kube::Error::Api(s) => match s.code {
            400 | 422 => ApiError::bad_request(s.message),
            403 => ApiError::forbidden(s.message),
            404 => ApiError::not_found(s.message),
            409 => ApiError::conflict(s.message),
            _ => ApiError::new(StatusCode::BAD_GATEWAY, "Kubernetes request failed", s.message),
        },
        other => {
            ApiError::new(StatusCode::BAD_GATEWAY, "Unable to reach the Kubernetes environment", other.to_string())
        }
    }
}

/// Validates an object name (DNS subdomain).
pub(super) fn object_name(name: &str) -> ApiResult<()> {
    if crane_kube::exec::valid_name(name, 253) { Ok(()) } else { Err(ApiError::bad_request("Invalid object name")) }
}

/// Validates a name of an existing object to delete: RBAC names may contain `:`
/// (`system:...`), so only characters unsafe in a URL path segment are refused.
pub(super) fn loose_name(n: &str) -> ApiResult<()> {
    let ok = !n.is_empty()
        && n.len() <= 253
        && n.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | ':' | '_'));
    if ok { Ok(()) } else { Err(ApiError::bad_request("Invalid object name")) }
}

/// RFC 3339 text of a Kubernetes timestamp (empty when unset).
pub(super) fn ts(t: Option<&Time>) -> String {
    t.map(|t| t.0.to_string()).unwrap_or_default()
}

pub(super) fn labels(m: &ObjectMeta) -> StringMap {
    m.labels.clone().unwrap_or_default()
}

pub(super) fn annotations(m: &ObjectMeta) -> StringMap {
    m.annotations.clone().unwrap_or_default()
}

/// Query flag set to `true` (or `1`).
pub(super) fn flag(q: &BTreeMap<String, String>, key: &str) -> bool {
    q.get(key).is_some_and(|v| v == "true" || v == "1")
}

/// `{"namespace": ["name", ...]}` bodies of the batch delete calls.
pub(super) type NamespacedNames = BTreeMap<String, Vec<String>>;

/// Parses a batch-delete body and checks every namespace and name.
pub(super) fn parse_namespaced(ctx: &Ctx, body: &[u8]) -> ApiResult<NamespacedNames> {
    let m: NamespacedNames = serde_json::from_slice(body).map_err(|e| ApiError::bad_request(e.to_string()))?;
    for (ns, names) in &m {
        ctx.namespace(ns)?;
        names.iter().try_for_each(|n| loose_name(n))?;
    }
    Ok(m)
}

/// Parses a Kubernetes helper payload case-insensitively, keeping user map keys.
pub(super) fn parse_kube<T: DeserializeOwned>(body: &[u8]) -> ApiResult<T> {
    crane_compat::input::parse_with(body, crane_compat::kubernetes::KUBE_OPAQUE_KEYS)
        .map_err(|e| ApiError::bad_request(e.to_string()))
}

/// Deletes namespaced objects; a missing object is not an error.
pub(super) async fn delete_namespaced<K>(ctx: &Ctx, items: &NamespacedNames) -> ApiResult<()>
where
    K: kube::Resource<Scope = NamespaceResourceScope, DynamicType = ()> + Clone + DeserializeOwned + Debug,
{
    for (ns, names) in items {
        let api = ctx.api::<K>(Some(ns));
        for n in names {
            match api.delete(n, &Default::default()).await {
                Ok(_) => {}
                Err(kube::Error::Api(s)) if s.code == 404 => {}
                Err(e) => return Err(kube_err(e)),
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_and_timestamps() {
        let q: BTreeMap<String, String> = [("a".into(), "true".into()), ("b".into(), "0".into())].into();
        assert!(flag(&q, "a") && !flag(&q, "b") && !flag(&q, "c"));
        assert_eq!(ts(None), "");
        let t = Time("2024-01-02T03:04:05Z".parse().unwrap());
        assert_eq!(ts(Some(&t)), "2024-01-02T03:04:05Z");
    }
}
