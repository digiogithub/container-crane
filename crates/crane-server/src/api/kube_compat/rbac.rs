//! RBAC objects: cluster roles and bindings (cluster managers only), roles, role
//! bindings and service accounts (filtered by namespace), and their batch deletes.
//! Deletes need `environment.manage`, like RBAC writes through the proxy.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use crane_compat::kubernetes::{RbacBinding, RbacRole, ServiceAccount as SaDto};
use crane_core::rbac::Permission;
use k8s_openapi::api::core::v1::ServiceAccount;
use k8s_openapi::api::rbac::v1::{ClusterRole, ClusterRoleBinding, Role, RoleBinding, RoleRef, Subject};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use kube::Api;
use kube::api::ListParams;
use serde_json::Value;

use super::{Ctx, annotations, delete_namespaced, kube_err, labels, loose_name, parse_namespaced, ts};
use crate::api::auth::Auth;
use crate::api::error::{ApiError, ApiResult};
use crate::state::AppState;

/// Built-in objects: `system:` names and anything in `kube-system`.
pub fn is_system(m: &ObjectMeta) -> bool {
    m.name.as_deref().is_some_and(|n| n.starts_with("system:")) || m.namespace.as_deref() == Some("kube-system")
}

fn role(m: &ObjectMeta) -> RbacRole {
    RbacRole {
        uid: m.uid.clone().unwrap_or_default(),
        name: m.name.clone().unwrap_or_default(),
        namespace: m.namespace.clone().unwrap_or_default(),
        creation_date: ts(m.creation_timestamp.as_ref()),
        is_system: is_system(m),
    }
}

fn binding(m: &ObjectMeta, role_ref: &RoleRef, subjects: Option<&Vec<Subject>>) -> RbacBinding {
    RbacBinding {
        uid: m.uid.clone().unwrap_or_default(),
        name: m.name.clone().unwrap_or_default(),
        namespace: m.namespace.clone().unwrap_or_default(),
        role_ref: serde_json::to_value(role_ref).unwrap_or(Value::Null),
        subjects: subjects.into_iter().flatten().filter_map(|s| serde_json::to_value(s).ok()).collect(),
        creation_date: ts(m.creation_timestamp.as_ref()),
        is_system: is_system(m),
    }
}

async fn cluster_ctx(state: &AppState, auth: &Auth, id: i64, p: Permission) -> ApiResult<Ctx> {
    let ctx = Ctx::new(state, auth, id, p).await?;
    ctx.cluster()?;
    Ok(ctx)
}

/// `GET /api/kubernetes/{id}/clusterroles`.
pub async fn cluster_roles(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> ApiResult<Json<Vec<RbacRole>>> {
    let ctx = cluster_ctx(&state, &auth, id, Permission::ResourceRead).await?;
    let items = Api::<ClusterRole>::all(ctx.client.clone()).list(&ListParams::default()).await.map_err(kube_err)?;
    Ok(Json(items.iter().map(|r| role(&r.metadata)).collect()))
}

/// `GET /api/kubernetes/{id}/clusterrolebindings`.
pub async fn cluster_role_bindings(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> ApiResult<Json<Vec<RbacBinding>>> {
    let ctx = cluster_ctx(&state, &auth, id, Permission::ResourceRead).await?;
    let items =
        Api::<ClusterRoleBinding>::all(ctx.client.clone()).list(&ListParams::default()).await.map_err(kube_err)?;
    Ok(Json(items.iter().map(|b| binding(&b.metadata, &b.role_ref, b.subjects.as_ref())).collect()))
}

/// `GET /api/kubernetes/{id}/roles`.
pub async fn roles(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<Json<Vec<RbacRole>>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    let items = ctx.list::<Role>(None, &ListParams::default()).await?;
    Ok(Json(items.iter().map(|r| role(&r.metadata)).collect()))
}

/// `GET /api/kubernetes/{id}/rolebindings`.
pub async fn role_bindings(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> ApiResult<Json<Vec<RbacBinding>>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    let items = ctx.list::<RoleBinding>(None, &ListParams::default()).await?;
    Ok(Json(items.iter().map(|b| binding(&b.metadata, &b.role_ref, b.subjects.as_ref())).collect()))
}

pub fn service_account_dto(s: &ServiceAccount) -> SaDto {
    let m = &s.metadata;
    SaDto {
        uid: m.uid.clone().unwrap_or_default(),
        name: m.name.clone().unwrap_or_default(),
        namespace: m.namespace.clone().unwrap_or_default(),
        labels: labels(m),
        annotations: annotations(m),
        image_pull_secrets: s
            .image_pull_secrets
            .iter()
            .flatten()
            .filter_map(|r| serde_json::to_value(r).ok())
            .collect(),
        automount_service_account_token: s.automount_service_account_token,
        creation_date: ts(m.creation_timestamp.as_ref()),
        is_system: is_system(m) || m.name.as_deref() == Some("default"),
    }
}

/// `GET /api/kubernetes/{id}/serviceaccounts`.
pub async fn service_accounts(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> ApiResult<Json<Vec<SaDto>>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    let items = ctx.list::<ServiceAccount>(None, &ListParams::default()).await?;
    Ok(Json(items.iter().map(service_account_dto).collect()))
}

async fn delete_cluster<K>(state: &AppState, auth: &Auth, id: i64, body: &[u8]) -> ApiResult<StatusCode>
where
    K: kube::Resource<Scope = k8s_openapi::ClusterResourceScope, DynamicType = ()>
        + Clone
        + serde::de::DeserializeOwned
        + std::fmt::Debug,
{
    let ctx = cluster_ctx(state, auth, id, Permission::EnvironmentManage).await?;
    let names: Vec<String> = serde_json::from_slice(body).map_err(|e| ApiError::bad_request(e.to_string()))?;
    names.iter().try_for_each(|n| loose_name(n))?;
    let api = Api::<K>::all(ctx.client.clone());
    for n in &names {
        match api.delete(n, &Default::default()).await {
            Ok(_) => {}
            Err(kube::Error::Api(s)) if s.code == 404 => {}
            Err(e) => return Err(kube_err(e)),
        }
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/kubernetes/{id}/cluster_roles/delete` with a list of names.
pub async fn delete_cluster_roles(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<StatusCode> {
    delete_cluster::<ClusterRole>(&state, &auth, id, &body).await
}

/// `POST /api/kubernetes/{id}/cluster_role_bindings/delete` with a list of names.
pub async fn delete_cluster_role_bindings(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<StatusCode> {
    delete_cluster::<ClusterRoleBinding>(&state, &auth, id, &body).await
}

/// `POST /api/kubernetes/{id}/roles/delete` with `{"namespace": ["name"]}`.
pub async fn delete_roles(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<StatusCode> {
    let ctx = Ctx::new(&state, &auth, id, Permission::EnvironmentManage).await?;
    delete_namespaced::<Role>(&ctx, &parse_namespaced(&ctx, &body)?).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/kubernetes/{id}/role_bindings/delete` with `{"namespace": ["name"]}`.
pub async fn delete_role_bindings(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<StatusCode> {
    let ctx = Ctx::new(&state, &auth, id, Permission::EnvironmentManage).await?;
    delete_namespaced::<RoleBinding>(&ctx, &parse_namespaced(&ctx, &body)?).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/kubernetes/{id}/service_accounts/delete` with `{"namespace": ["name"]}`.
pub async fn delete_service_accounts(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<StatusCode> {
    let ctx = Ctx::new(&state, &auth, id, Permission::EnvironmentManage).await?;
    delete_namespaced::<ServiceAccount>(&ctx, &parse_namespaced(&ctx, &body)?).await?;
    Ok(StatusCode::NO_CONTENT)
}

// --- service account image pull secrets ------------------------------------------------

/// Secret names of an image pull secrets body: a list of names or of `{"name"}`
/// references, bare or under `secretNames` (the reference payload) or `imagePullSecrets`.
pub fn pull_secret_names(body: &[u8]) -> ApiResult<Vec<String>> {
    let v: Value = serde_json::from_slice(body).map_err(|e| ApiError::bad_request(e.to_string()))?;
    let list = match &v {
        Value::Array(a) => a.clone(),
        Value::Object(o) => o
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("secretNames") || k.eq_ignore_ascii_case("imagePullSecrets"))
            .and_then(|(_, v)| v.as_array().cloned())
            .ok_or_else(|| ApiError::bad_request("secretNames must be a list"))?,
        _ => return Err(ApiError::bad_request("Expected a list of secret names")),
    };
    let mut out: Vec<String> = Vec::new();
    for item in list {
        let name = match &item {
            Value::String(s) => Some(s.clone()),
            Value::Object(o) => {
                o.iter().find(|(k, _)| k.eq_ignore_ascii_case("name")).and_then(|(_, v)| v.as_str().map(str::to_owned))
            }
            _ => None,
        }
        .ok_or_else(|| ApiError::bad_request("Each image pull secret is a name or {\"name\": ...}"))?;
        super::object_name(&name)?;
        if !out.contains(&name) {
            out.push(name);
        }
    }
    Ok(out)
}

fn secret_names(sa: &ServiceAccount) -> Vec<String> {
    sa.image_pull_secrets.iter().flatten().map(|r| r.name.clone()).filter(|n| !n.is_empty()).collect()
}

/// `GET /api/kubernetes/{id}/namespaces/{ns}/service_accounts/{name}`.
pub async fn service_account(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns, name)): Path<(i64, String, String)>,
) -> ApiResult<Json<SaDto>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    ctx.namespace(&ns)?;
    super::object_name(&name)?;
    let sa = ctx.api::<ServiceAccount>(Some(&ns)).get(&name).await.map_err(kube_err)?;
    Ok(Json(service_account_dto(&sa)))
}

/// `GET /api/kubernetes/{id}/namespaces/{ns}/service_accounts/{name}/image_pull_secrets`:
/// the secret names.
pub async fn image_pull_secrets(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns, name)): Path<(i64, String, String)>,
) -> ApiResult<Json<Vec<String>>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    ctx.namespace(&ns)?;
    super::object_name(&name)?;
    let sa = ctx.api::<ServiceAccount>(Some(&ns)).get(&name).await.map_err(kube_err)?;
    Ok(Json(secret_names(&sa)))
}

/// `PUT /api/kubernetes/{id}/namespaces/{ns}/service_accounts/{name}/image_pull_secrets`:
/// replaces the list (`{"secretNames": [...]}`, `["name"]` or `{"imagePullSecrets": [...]}`);
/// returns the account.
pub async fn set_image_pull_secrets(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns, name)): Path<(i64, String, String)>,
    body: Bytes,
) -> ApiResult<Json<SaDto>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::Create).await?;
    ctx.namespace(&ns)?;
    super::object_name(&name)?;
    let names = pull_secret_names(&body)?;
    let refs: Vec<Value> = names.iter().map(|n| serde_json::json!({"name": n})).collect();
    let patch = serde_json::json!({"imagePullSecrets": refs});
    let sa = ctx
        .api::<ServiceAccount>(Some(&ns))
        .patch(&name, &kube::api::PatchParams::default(), &kube::api::Patch::Merge(&patch))
        .await
        .map_err(kube_err)?;
    Ok(Json(service_account_dto(&sa)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_objects() {
        let m = |name: &str, ns: Option<&str>| ObjectMeta {
            name: Some(name.into()),
            namespace: ns.map(str::to_owned),
            ..Default::default()
        };
        assert!(is_system(&m("system:controller", None)));
        assert!(is_system(&m("anything", Some("kube-system"))));
        assert!(!is_system(&m("app-reader", Some("apps"))));
        let sa = ServiceAccount { metadata: m("default", Some("apps")), ..Default::default() };
        assert!(service_account_dto(&sa).is_system);
        assert!(loose_name("system:auth-delegator").is_ok() && loose_name("a b").is_err());
    }

    #[test]
    fn pull_secret_bodies() {
        assert_eq!(pull_secret_names(br#"["a","b","a"]"#).unwrap(), ["a", "b"]);
        assert_eq!(pull_secret_names(br#"{"ImagePullSecrets":[{"Name":"x"},"y"]}"#).unwrap(), ["x", "y"]);
        assert_eq!(pull_secret_names(br#"{"secretNames":["r1","r2"]}"#).unwrap(), ["r1", "r2"]);
        assert!(pull_secret_names(br#"[]"#).unwrap().is_empty());
        assert!(pull_secret_names(br#"["Bad_Name"]"#).is_err());
        assert!(pull_secret_names(br#"{"other":[]}"#).is_err());
        assert!(pull_secret_names(br#"[1]"#).is_err());
    }
}
