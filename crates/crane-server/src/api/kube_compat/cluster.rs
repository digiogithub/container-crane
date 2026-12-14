//! Cluster information: version, RBAC check, dashboard counts, nodes and drain.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use crane_compat::kubernetes::{Dashboard, DrainPayload};
use crane_core::rbac::Permission;
use k8s_openapi::api::apps::v1::{DaemonSet, Deployment, StatefulSet};
use k8s_openapi::api::core::v1::{ConfigMap, Namespace, Node, PersistentVolumeClaim, Secret, Service};
use k8s_openapi::api::networking::v1::Ingress;
use kube::Api;
use kube::api::ListParams;
use serde_json::Value;

use super::{Ctx, kube_err, object_name};
use crate::api::auth::Auth;
use crate::api::error::{ApiError, ApiResult};
use crate::state::AppState;

/// `GET /api/kubernetes/{id}/version`: the cluster's version info plus capability flags.
pub async fn version(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::EnvironmentRead).await?;
    let info = ctx.client.apiserver_version().await.map_err(kube_err)?;
    let mut v = serde_json::to_value(info).map_err(ApiError::internal)?;
    if let Some(o) = v.as_object_mut() {
        // Pod restart (`pods/{name}/restart`) is not offered.
        o.insert("supportsPodRestart".into(), false.into());
    }
    Ok(Json(v))
}

/// `GET /api/kubernetes/{id}/rbac_enabled`: whether the RBAC API group is served.
pub async fn rbac_enabled(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<Json<bool>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::EnvironmentRead).await?;
    let groups = ctx.client.list_api_groups().await.map_err(kube_err)?;
    Ok(Json(groups.groups.iter().any(|g| g.name == "rbac.authorization.k8s.io")))
}

/// `GET /api/kubernetes/{id}/dashboard`: object counts in the namespaces the caller sees.
pub async fn dashboard(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<Json<Dashboard>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    let lp = ListParams::default();
    let namespaces = Api::<Namespace>::all(ctx.client.clone()).list_metadata(&lp).await.map_err(kube_err)?;
    let namespaces_count =
        namespaces.items.iter().filter(|n| ctx.sees(n.metadata.name.as_deref().unwrap_or(""))).count();
    let n = |v: usize| i64::try_from(v).unwrap_or(i64::MAX);
    let apps = ctx.list::<Deployment>(None, &lp).await?.len()
        + ctx.list::<StatefulSet>(None, &lp).await?.len()
        + ctx.list::<DaemonSet>(None, &lp).await?.len();
    Ok(Json(Dashboard {
        applications_count: n(apps),
        config_maps_count: n(ctx.list::<ConfigMap>(None, &lp).await?.len()),
        ingresses_count: n(ctx.list::<Ingress>(None, &lp).await?.len()),
        namespaces_count: n(namespaces_count),
        secrets_count: n(ctx.list::<Secret>(None, &lp).await?.len()),
        services_count: n(ctx.list::<Service>(None, &lp).await?.len()),
        volumes_count: n(ctx.list::<PersistentVolumeClaim>(None, &lp).await?.len()),
    }))
}

/// `GET /api/kubernetes/{id}/nodes`: the Node objects (readable by every user, as
/// through the proxy).
pub async fn nodes(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<Json<Vec<Node>>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    let list = Api::<Node>::all(ctx.client.clone()).list(&ListParams::default()).await.map_err(kube_err)?;
    Ok(Json(list.items))
}

/// `POST /api/kubernetes/{id}/nodes/{name}/drain`: cordon, then evict every pod that is
/// not a DaemonSet or mirror pod (needs `environment.manage`).
pub async fn drain(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, name)): Path<(i64, String)>,
    body: Bytes,
) -> ApiResult<StatusCode> {
    let ctx = Ctx::new(&state, &auth, id, Permission::EnvironmentManage).await?;
    ctx.cluster()?;
    object_name(&name)?;
    if !body.iter().all(u8::is_ascii_whitespace) {
        // Options are accepted for compatibility; the default drain is always used.
        let _: DrainPayload = crate::api::error::parse_body(&body)?;
    }
    let report = crane_kube::nodes::drain(&ctx.client, &name)
        .await
        .map_err(|e| ApiError::new(StatusCode::BAD_GATEWAY, "Node operation failed", e.to_string()))?;
    if !report.failed.is_empty() {
        return Err(ApiError::conflict(format!("Some pods could not be evicted: {}", report.failed.join("; "))));
    }
    tracing::info!(env = ctx.env.id, node = %name, evicted = report.evicted.len(), "node drained");
    Ok(StatusCode::NO_CONTENT)
}
