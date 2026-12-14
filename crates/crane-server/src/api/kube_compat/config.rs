//! ConfigMaps and Secrets: lists (with the workloads using them), CRUD.
//!
//! Values are exchanged as text: Secret values are decoded from their base64 wire form
//! (non-UTF-8 bytes are replaced) and are only returned to callers holding
//! `secret.read`.

use std::collections::{BTreeMap, BTreeSet};

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use crane_compat::kubernetes::{Configuration, ConfigurationOwner, ConfigurationWrite, StringMap};
use crane_core::rbac::Permission;
use k8s_openapi::ByteString;
use k8s_openapi::api::core::v1::{ConfigMap, Pod, PodSpec, Secret};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use kube::api::{ListParams, PostParams};

use super::{Ctx, annotations, flag, kube_err, labels, object_name, parse_kube, ts};
use crate::api::auth::Auth;
use crate::api::error::{ApiError, ApiResult};
use crate::state::AppState;

/// ConfigMap and Secret names a pod spec references (volumes, projected volumes,
/// env, envFrom; image pull secrets count as Secrets).
pub fn references(spec: &PodSpec) -> (BTreeSet<String>, BTreeSet<String>) {
    let (mut cms, mut secrets) = (BTreeSet::new(), BTreeSet::new());
    for v in spec.volumes.iter().flatten() {
        if let Some(c) = &v.config_map {
            cms.insert(c.name.clone());
        }
        if let Some(s) = v.secret.as_ref().and_then(|s| s.secret_name.clone()) {
            secrets.insert(s);
        }
        for src in v.projected.iter().flat_map(|p| p.sources.iter().flatten()) {
            if let Some(c) = &src.config_map {
                cms.insert(c.name.clone());
            }
            if let Some(s) = &src.secret {
                secrets.insert(s.name.clone());
            }
        }
    }
    for c in spec.containers.iter().chain(spec.init_containers.iter().flatten()) {
        for e in c.env.iter().flatten() {
            let from = e.value_from.as_ref();
            if let Some(r) = from.and_then(|f| f.config_map_key_ref.as_ref()) {
                cms.insert(r.name.clone());
            }
            if let Some(r) = from.and_then(|f| f.secret_key_ref.as_ref()) {
                secrets.insert(r.name.clone());
            }
        }
        for e in c.env_from.iter().flatten() {
            if let Some(r) = &e.config_map_ref {
                cms.insert(r.name.clone());
            }
            if let Some(r) = &e.secret_ref {
                secrets.insert(r.name.clone());
            }
        }
    }
    for s in spec.image_pull_secrets.iter().flatten() {
        secrets.insert(s.name.clone());
    }
    (cms, secrets)
}

/// The workload a pod belongs to: a ReplicaSet created by a Deployment is reported as
/// the Deployment; a pod without owner as itself.
pub fn workload_of(pod: &Pod) -> ConfigurationOwner {
    let m = &pod.metadata;
    let owner = m
        .owner_references
        .iter()
        .flatten()
        .find(|o| o.controller == Some(true))
        .or_else(|| m.owner_references.as_ref().and_then(|o| o.first()));
    match owner {
        Some(o) => {
            let hash = m.labels.as_ref().and_then(|l| l.get("pod-template-hash"));
            match hash.and_then(|h| o.name.strip_suffix(&format!("-{h}"))) {
                Some(dep) if o.kind == "ReplicaSet" => {
                    ConfigurationOwner { id: o.uid.clone(), name: dep.to_owned(), resource_kind: "Deployment".into() }
                }
                _ => ConfigurationOwner { id: o.uid.clone(), name: o.name.clone(), resource_kind: o.kind.clone() },
            }
        }
        None => ConfigurationOwner {
            id: m.uid.clone().unwrap_or_default(),
            name: m.name.clone().unwrap_or_default(),
            resource_kind: "Pod".into(),
        },
    }
}

/// Users of each `(namespace, name)`, for ConfigMaps (`secrets == false`) or Secrets.
type Usage = BTreeMap<(String, String), Vec<ConfigurationOwner>>;

pub fn usage(pods: &[Pod], secrets: bool) -> Usage {
    let mut m: Usage = BTreeMap::new();
    for p in pods {
        let Some(spec) = &p.spec else { continue };
        let ns = p.metadata.namespace.clone().unwrap_or_default();
        let (cms, secs) = references(spec);
        let owner = workload_of(p);
        for name in if secrets { secs } else { cms } {
            let users = m.entry((ns.clone(), name)).or_default();
            if !users.contains(&owner) {
                users.push(owner.clone());
            }
        }
    }
    m
}

fn with_usage(mut c: Configuration, usage: Option<&Usage>) -> Configuration {
    if let Some(owners) = usage.and_then(|u| u.get(&(c.namespace.clone(), c.name.clone()))) {
        c.is_used = !owners.is_empty();
        if let Some(first) = owners.first() {
            c.configuration_owner = first.name.clone();
            c.configuration_owner_id = first.id.clone();
        }
        c.configuration_owners = owners.clone();
    }
    c
}

fn base(m: &ObjectMeta) -> Configuration {
    Configuration {
        uid: m.uid.clone().unwrap_or_default(),
        name: m.name.clone().unwrap_or_default(),
        namespace: m.namespace.clone().unwrap_or_default(),
        annotations: annotations(m),
        labels: labels(m),
        creation_date: ts(m.creation_timestamp.as_ref()),
        ..Default::default()
    }
}

pub fn configmap_dto(cm: &ConfigMap) -> Configuration {
    let mut data = cm.data.clone().unwrap_or_default();
    for (k, v) in cm.binary_data.iter().flatten() {
        data.insert(k.clone(), String::from_utf8_lossy(&v.0).into_owned());
    }
    Configuration { data: Some(data), ..base(&cm.metadata) }
}

/// A Secret; `with_data` decides whether its values are included.
pub fn secret_dto(s: &Secret, with_data: bool) -> Configuration {
    let mut data: StringMap =
        s.data.iter().flatten().map(|(k, v)| (k.clone(), String::from_utf8_lossy(&v.0).into_owned())).collect();
    data.extend(s.string_data.clone().unwrap_or_default());
    Configuration {
        data: with_data.then_some(data),
        secret_type: Some(s.type_.clone().unwrap_or_else(|| "Opaque".into())),
        ..base(&s.metadata)
    }
}

async fn pod_usage(ctx: &Ctx, ns: Option<&str>, secrets: bool) -> ApiResult<Usage> {
    Ok(usage(&ctx.list::<Pod>(ns, &ListParams::default()).await?, secrets))
}

async fn configmaps(ctx: &Ctx, ns: Option<&str>, used: bool) -> ApiResult<Vec<Configuration>> {
    let usage = if used { Some(pod_usage(ctx, ns, false).await?) } else { None };
    let items = ctx.list::<ConfigMap>(ns, &ListParams::default()).await?;
    Ok(items.iter().map(|c| with_usage(configmap_dto(c), usage.as_ref())).collect())
}

async fn secrets(ctx: &Ctx, ns: Option<&str>, used: bool) -> ApiResult<Vec<Configuration>> {
    let usage = if used { Some(pod_usage(ctx, ns, true).await?) } else { None };
    let with_data = ctx.acc.allows(Permission::SecretRead);
    let items = ctx.list::<Secret>(ns, &ListParams::default()).await?;
    Ok(items.iter().map(|s| with_usage(secret_dto(s, with_data), usage.as_ref())).collect())
}

type Q = Query<BTreeMap<String, String>>;

/// `GET /api/kubernetes/{id}/configmaps` (`isUsed`).
pub async fn list_configmaps(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    Query(q): Q,
) -> ApiResult<Json<Vec<Configuration>>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    Ok(Json(configmaps(&ctx, None, flag(&q, "isUsed")).await?))
}

/// `GET /api/kubernetes/{id}/configmaps/count`.
pub async fn count_configmaps(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> ApiResult<Json<usize>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    Ok(Json(ctx.list::<ConfigMap>(None, &ListParams::default()).await?.len()))
}

/// `GET /api/kubernetes/{id}/namespaces/{ns}/configmaps` (`isUsed`).
pub async fn list_ns_configmaps(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns)): Path<(i64, String)>,
    Query(q): Q,
) -> ApiResult<Json<Vec<Configuration>>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    ctx.namespace(&ns)?;
    Ok(Json(configmaps(&ctx, Some(&ns), flag(&q, "isUsed")).await?))
}

/// `GET /api/kubernetes/{id}/namespaces/{ns}/configmaps/{name}`.
pub async fn get_configmap(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns, name)): Path<(i64, String, String)>,
) -> ApiResult<Json<Configuration>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    ctx.namespace(&ns)?;
    object_name(&name)?;
    let cm = ctx.api::<ConfigMap>(Some(&ns)).get(&name).await.map_err(kube_err)?;
    let usage = pod_usage(&ctx, Some(&ns), false).await?;
    Ok(Json(with_usage(configmap_dto(&cm), Some(&usage))))
}

fn meta(ns: &str, p: &ConfigurationWrite) -> ObjectMeta {
    ObjectMeta {
        name: Some(p.name.clone()),
        namespace: Some(ns.to_owned()),
        labels: p.labels.clone(),
        annotations: p.annotations.clone(),
        ..Default::default()
    }
}

/// `POST /api/kubernetes/{id}/namespaces/{ns}/configmaps`.
pub async fn create_configmap(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns)): Path<(i64, String)>,
    body: Bytes,
) -> ApiResult<Json<Configuration>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::Create).await?;
    ctx.namespace(&ns)?;
    let p: ConfigurationWrite = parse_kube(&body)?;
    object_name(&p.name)?;
    let cm = ConfigMap { metadata: meta(&ns, &p), data: p.data.clone(), ..Default::default() };
    let created = ctx.api::<ConfigMap>(Some(&ns)).create(&PostParams::default(), &cm).await.map_err(kube_err)?;
    Ok(Json(configmap_dto(&created)))
}

/// `PUT /api/kubernetes/{id}/namespaces/{ns}/configmaps/{name}`: a missing field keeps
/// the live value.
pub async fn update_configmap(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns, name)): Path<(i64, String, String)>,
    body: Bytes,
) -> ApiResult<Json<Configuration>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::Create).await?;
    ctx.namespace(&ns)?;
    object_name(&name)?;
    let p: ConfigurationWrite = parse_kube(&body)?;
    if !p.name.is_empty() && p.name != name {
        return Err(ApiError::bad_request("A ConfigMap cannot be renamed"));
    }
    let api = ctx.api::<ConfigMap>(Some(&ns));
    let mut cm = api.get(&name).await.map_err(kube_err)?;
    if let Some(d) = p.data {
        cm.data = Some(d);
        cm.binary_data = None;
    }
    if p.labels.is_some() {
        cm.metadata.labels = p.labels;
    }
    if p.annotations.is_some() {
        cm.metadata.annotations = p.annotations;
    }
    let updated = api.replace(&name, &PostParams::default(), &cm).await.map_err(kube_err)?;
    Ok(Json(configmap_dto(&updated)))
}

/// `DELETE /api/kubernetes/{id}/namespaces/{ns}/configmaps/{name}`.
pub async fn delete_configmap(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns, name)): Path<(i64, String, String)>,
) -> ApiResult<StatusCode> {
    let ctx = Ctx::new(&state, &auth, id, Permission::Delete).await?;
    ctx.namespace(&ns)?;
    object_name(&name)?;
    ctx.api::<ConfigMap>(Some(&ns)).delete(&name, &Default::default()).await.map_err(kube_err)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/kubernetes/{id}/secrets` (`isUsed`); values only with `secret.read`.
pub async fn list_secrets(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    Query(q): Q,
) -> ApiResult<Json<Vec<Configuration>>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    Ok(Json(secrets(&ctx, None, flag(&q, "isUsed")).await?))
}

/// `GET /api/kubernetes/{id}/secrets/count`.
pub async fn count_secrets(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<Json<usize>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    Ok(Json(ctx.list::<Secret>(None, &ListParams::default()).await?.len()))
}

/// `GET /api/kubernetes/{id}/namespaces/{ns}/secrets` (`isUsed`).
pub async fn list_ns_secrets(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns)): Path<(i64, String)>,
    Query(q): Q,
) -> ApiResult<Json<Vec<Configuration>>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    ctx.namespace(&ns)?;
    Ok(Json(secrets(&ctx, Some(&ns), flag(&q, "isUsed")).await?))
}

/// `GET /api/kubernetes/{id}/namespaces/{ns}/secrets/{name}`.
pub async fn get_secret(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns, name)): Path<(i64, String, String)>,
) -> ApiResult<Json<Configuration>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    ctx.namespace(&ns)?;
    object_name(&name)?;
    let s = ctx.api::<Secret>(Some(&ns)).get(&name).await.map_err(kube_err)?;
    let usage = pod_usage(&ctx, Some(&ns), true).await?;
    Ok(Json(with_usage(secret_dto(&s, ctx.acc.allows(Permission::SecretRead)), Some(&usage))))
}

fn bytes(m: StringMap) -> BTreeMap<String, ByteString> {
    m.into_iter().map(|(k, v)| (k, ByteString(v.into_bytes()))).collect()
}

/// `POST /api/kubernetes/{id}/namespaces/{ns}/secrets` (values as text).
pub async fn create_secret(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns)): Path<(i64, String)>,
    body: Bytes,
) -> ApiResult<Json<Configuration>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::Create).await?;
    ctx.namespace(&ns)?;
    let p: ConfigurationWrite = parse_kube(&body)?;
    object_name(&p.name)?;
    let s = Secret {
        metadata: meta(&ns, &p),
        data: p.data.clone().map(bytes),
        type_: Some(p.secrettype.clone().filter(|t| !t.is_empty()).unwrap_or_else(|| "Opaque".into())),
        ..Default::default()
    };
    let created = ctx.api::<Secret>(Some(&ns)).create(&PostParams::default(), &s).await.map_err(kube_err)?;
    Ok(Json(secret_dto(&created, false)))
}

/// `PUT /api/kubernetes/{id}/namespaces/{ns}/secrets/{name}`: a missing field keeps the
/// live value; the type cannot change. Returns the metadata only.
pub async fn update_secret(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns, name)): Path<(i64, String, String)>,
    body: Bytes,
) -> ApiResult<Json<Configuration>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::Create).await?;
    ctx.namespace(&ns)?;
    object_name(&name)?;
    let p: ConfigurationWrite = parse_kube(&body)?;
    if !p.name.is_empty() && p.name != name {
        return Err(ApiError::bad_request("A Secret cannot be renamed"));
    }
    let api = ctx.api::<Secret>(Some(&ns));
    let mut s = api.get(&name).await.map_err(kube_err)?;
    let current_type = s.type_.clone().unwrap_or_else(|| "Opaque".into());
    if let Some(t) = p.secrettype.as_deref().filter(|t| !t.is_empty() && *t != current_type) {
        return Err(ApiError::bad_request(format!("The secret type cannot change ({current_type} to {t})")));
    }
    if let Some(d) = p.data {
        s.data = Some(bytes(d));
        s.string_data = None;
    }
    if p.labels.is_some() {
        s.metadata.labels = p.labels;
    }
    if p.annotations.is_some() {
        s.metadata.annotations = p.annotations;
    }
    let updated = api.replace(&name, &PostParams::default(), &s).await.map_err(kube_err)?;
    Ok(Json(secret_dto(&updated, false)))
}

/// `DELETE /api/kubernetes/{id}/namespaces/{ns}/secrets/{name}`.
pub async fn delete_secret(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns, name)): Path<(i64, String, String)>,
) -> ApiResult<StatusCode> {
    let ctx = Ctx::new(&state, &auth, id, Permission::Delete).await?;
    ctx.namespace(&ns)?;
    object_name(&name)?;
    ctx.api::<Secret>(Some(&ns)).delete(&name, &Default::default()).await.map_err(kube_err)?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use k8s_openapi::api::core::v1::{
        ConfigMapEnvSource, ConfigMapVolumeSource, Container, EnvFromSource, EnvVar, EnvVarSource,
        LocalObjectReference, SecretKeySelector, SecretVolumeSource, Volume,
    };
    use k8s_openapi::apimachinery::pkg::apis::meta::v1::OwnerReference;

    fn pod() -> Pod {
        Pod {
            metadata: ObjectMeta {
                name: Some("web-5d9f7-abcde".into()),
                namespace: Some("apps".into()),
                labels: Some([("pod-template-hash".to_owned(), "5d9f7".to_owned())].into()),
                owner_references: Some(vec![OwnerReference {
                    kind: "ReplicaSet".into(),
                    name: "web-5d9f7".into(),
                    uid: "rs1".into(),
                    controller: Some(true),
                    ..Default::default()
                }]),
                ..Default::default()
            },
            spec: Some(PodSpec {
                volumes: Some(vec![
                    Volume {
                        name: "c".into(),
                        config_map: Some(ConfigMapVolumeSource { name: "settings".into(), ..Default::default() }),
                        ..Default::default()
                    },
                    Volume {
                        name: "s".into(),
                        secret: Some(SecretVolumeSource { secret_name: Some("tls".into()), ..Default::default() }),
                        ..Default::default()
                    },
                ]),
                containers: vec![Container {
                    name: "app".into(),
                    env: Some(vec![EnvVar {
                        name: "TOKEN".into(),
                        value_from: Some(EnvVarSource {
                            secret_key_ref: Some(SecretKeySelector {
                                name: "creds".into(),
                                key: "t".into(),
                                ..Default::default()
                            }),
                            ..Default::default()
                        }),
                        ..Default::default()
                    }]),
                    env_from: Some(vec![EnvFromSource {
                        config_map_ref: Some(ConfigMapEnvSource { name: "env".into(), ..Default::default() }),
                        ..Default::default()
                    }]),
                    ..Default::default()
                }],
                image_pull_secrets: Some(vec![LocalObjectReference { name: "regcred".into() }]),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn pod_references_and_owner() {
        let p = pod();
        let (cms, secs) = references(p.spec.as_ref().unwrap());
        assert_eq!(cms.into_iter().collect::<Vec<_>>(), ["env", "settings"]);
        assert_eq!(secs.into_iter().collect::<Vec<_>>(), ["creds", "regcred", "tls"]);
        let o = workload_of(&p);
        assert_eq!((o.name.as_str(), o.resource_kind.as_str()), ("web", "Deployment"));
        let u = usage(&[p.clone(), p], false);
        assert_eq!(u[&("apps".to_owned(), "settings".to_owned())].len(), 1, "deduplicated");
    }

    #[test]
    fn secret_values_are_gated() {
        let s = Secret {
            metadata: ObjectMeta { name: Some("creds".into()), namespace: Some("apps".into()), ..Default::default() },
            data: Some([("token".to_owned(), ByteString(b"t0p".to_vec()))].into()),
            ..Default::default()
        };
        assert_eq!(secret_dto(&s, true).data.unwrap()["token"], "t0p");
        let hidden = secret_dto(&s, false);
        assert!(hidden.data.is_none());
        assert_eq!(hidden.secret_type.as_deref(), Some("Opaque"));
        let used = with_usage(secret_dto(&s, false), Some(&usage(&[pod()], true)));
        assert!(used.is_used && used.configuration_owner == "web");
    }
}
