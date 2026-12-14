//! Resource over-commit: whether namespace quotas may add up to more than the cluster
//! has. Allowed by default; when it is off, the CPU and memory quotas of all namespaces
//! together must fit in the nodes' allocatable capacity minus a reserve kept for the
//! system (a percentage, 20 by default).
//!
//! Stored in the environment configuration under [`KEY`]:
//! `{"enabled": true, "reserve_percent": 20}`.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use crane_core::rbac::Permission;
use k8s_openapi::api::core::v1::{Node, ResourceQuota};
use kube::Api;
use kube::api::ListParams;
use serde::{Deserialize, Serialize};

use super::apps::{bytes, millicores};
use super::{Ctx, kube_err};
use crate::api::auth::Auth;
use crate::api::error::{ApiError, ApiResult, parse_body};
use crate::state::AppState;

const KEY: &str = "kubernetes_resource_overcommit";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Policy {
    pub enabled: bool,
    pub reserve_percent: u8,
}

impl Default for Policy {
    fn default() -> Self {
        Self { enabled: true, reserve_percent: 20 }
    }
}

pub async fn load(state: &AppState, env: i64) -> ApiResult<Policy> {
    let c = state.store().environment_config(env).await?;
    Ok(c.get(KEY).and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default())
}

/// CPU (millicores) and memory (bytes).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Amount {
    pub cpu: i64,
    pub memory: i64,
}

/// What a quota reserves: its `requests.*`, else its limits, else the bare resource.
pub fn quota_amount(q: &ResourceQuota) -> Amount {
    let hard = q.spec.as_ref().and_then(|s| s.hard.as_ref());
    let get = |names: [&str; 3]| names.iter().find_map(|n| hard.and_then(|h| h.get(*n)).map(|v| v.0.clone()));
    Amount {
        cpu: get(["requests.cpu", "limits.cpu", "cpu"]).map(|v| millicores(&v)).unwrap_or(0),
        memory: get(["requests.memory", "limits.memory", "memory"]).map(|v| bytes(&v)).unwrap_or(0),
    }
}

/// Allocatable capacity of the schedulable nodes.
pub fn capacity(nodes: &[Node]) -> Amount {
    let mut a = Amount::default();
    for n in nodes.iter().filter(|n| !n.spec.as_ref().and_then(|s| s.unschedulable).unwrap_or(false)) {
        let alloc = n.status.as_ref().and_then(|s| s.allocatable.as_ref());
        a.cpu += alloc.and_then(|m| m.get("cpu")).map(|q| millicores(&q.0)).unwrap_or(0);
        a.memory += alloc.and_then(|m| m.get("memory")).map(|q| bytes(&q.0)).unwrap_or(0);
    }
    a
}

/// What is left for one namespace: capacity minus the reserve minus the other
/// namespaces' quotas.
pub fn available(policy: &Policy, cap: Amount, others: Amount) -> Amount {
    let keep = |v: i64| v - v * i64::from(policy.reserve_percent) / 100;
    Amount { cpu: keep(cap.cpu) - others.cpu, memory: keep(cap.memory) - others.memory }
}

/// Refuses `want` for `ns` when over-commit is off and it does not fit.
pub async fn check(state: &AppState, ctx: &Ctx, ns: &str, want: &ResourceQuota) -> ApiResult<()> {
    let policy = load(state, ctx.env.id).await?;
    if policy.enabled {
        return Ok(());
    }
    let (cap, others) = usage(ctx, Some(ns)).await?;
    let free = available(&policy, cap, others);
    let w = quota_amount(want);
    let gib = |b: i64| b as f64 / 1_073_741_824.0;
    if w.cpu > free.cpu.max(0) || w.memory > free.memory.max(0) {
        return Err(ApiError::bad_request(format!(
            "Resource over-commit is disabled: this namespace can get at most {:.2} CPU and {:.2} GiB of memory",
            free.cpu.max(0) as f64 / 1000.0,
            gib(free.memory.max(0))
        )));
    }
    Ok(())
}

/// Cluster capacity and the quotas of every namespace but `except`.
async fn usage(ctx: &Ctx, except: Option<&str>) -> ApiResult<(Amount, Amount)> {
    let nodes = Api::<Node>::all(ctx.client.clone()).list(&ListParams::default()).await.map_err(kube_err)?;
    let quotas = Api::<ResourceQuota>::all(ctx.client.clone()).list(&ListParams::default()).await.map_err(kube_err)?;
    let mut others = Amount::default();
    for q in quotas.items.iter().filter(|q| q.metadata.namespace.as_deref() != except) {
        let a = quota_amount(q);
        others.cpu += a.cpu;
        others.memory += a.memory;
    }
    Ok((capacity(&nodes.items), others))
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    enabled: bool,
    reserve_percent: u8,
    capacity: Amount,
    /// Sum of all namespace quotas.
    assigned: Amount,
}

/// `GET /api/kubernetes/{id}/resource_overcommit` (environment managers).
pub async fn get(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<Json<View>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::EnvironmentManage).await?;
    ctx.cluster()?;
    let p = load(&state, id).await?;
    let (capacity, assigned) = usage(&ctx, None).await?;
    Ok(Json(View { enabled: p.enabled, reserve_percent: p.reserve_percent, capacity, assigned }))
}

/// Body of the PUT (keys are matched case-insensitively).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct Write {
    enabled: bool,
    #[serde(default, rename = "reservepercent")]
    reserve_percent: Option<u8>,
}

/// `PUT /api/kubernetes/{id}/resource_overcommit` `{enabled, reservePercent}`.
pub async fn put(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>, body: Bytes) -> ApiResult<Json<View>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::EnvironmentManage).await?;
    ctx.cluster()?;
    let w: Write = parse_body(&body)?;
    let current = load(&state, id).await?;
    let reserve_percent = w.reserve_percent.unwrap_or(current.reserve_percent);
    if reserve_percent > 90 {
        return Err(ApiError::bad_request("The reserve must be between 0 and 90 percent"));
    }
    let mut config = state.store().environment_config(id).await?;
    let obj = config.as_object_mut().ok_or_else(|| ApiError::internal("environment configuration is not an object"))?;
    let policy = Policy { enabled: w.enabled, reserve_percent };
    obj.insert(KEY.into(), serde_json::to_value(policy).map_err(ApiError::internal)?);
    state.store().set_environment_config(id, &config).await?;
    tracing::info!(env = id, enabled = policy.enabled, reserve = policy.reserve_percent, "resource over-commit set");
    let (capacity, assigned) = usage(&ctx, None).await?;
    Ok(Json(View { enabled: policy.enabled, reserve_percent, capacity, assigned }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use k8s_openapi::api::core::v1::ResourceQuotaSpec;
    use k8s_openapi::apimachinery::pkg::api::resource::Quantity;

    #[test]
    fn amounts_and_room() {
        let q = |pairs: &[(&str, &str)]| ResourceQuota {
            spec: Some(ResourceQuotaSpec {
                hard: Some(pairs.iter().map(|(k, v)| ((*k).to_owned(), Quantity((*v).to_owned()))).collect()),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(
            quota_amount(&q(&[("requests.cpu", "500m"), ("limits.cpu", "2"), ("limits.memory", "1Gi")])),
            Amount { cpu: 500, memory: 1 << 30 }
        );
        assert_eq!(quota_amount(&q(&[])), Amount::default());
        let p = Policy { enabled: false, reserve_percent: 20 };
        let free = available(&p, Amount { cpu: 4000, memory: 10 << 30 }, Amount { cpu: 1000, memory: 2 << 30 });
        assert_eq!(free.cpu, 4000 - 800 - 1000);
        assert_eq!(free.memory, (10i64 << 30) - (2i64 << 30) - (10i64 << 30) / 5);
    }
}
