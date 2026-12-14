//! Deployment and claim writes in the reference's form-driven model:
//! `POST`/`PUT`/`PATCH /api/kubernetes/{id}/namespaces/{ns}/deployments[/{name}]` and
//! `POST /api/kubernetes/{id}/namespaces/{ns}/persistent_volume_claims`.
//!
//! The payload names only the fields the forms drive. An update is merged onto the live
//! deployment (strategy, probes, affinity, other volumes... are kept) and replaced with
//! its resource version, so a concurrent change is a 409.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use crane_compat::kubernetes::{
    ContainerWrite, DEPLOYMENT_OPAQUE_KEYS, DeploymentPatch, DeploymentWrite, PersistentVolumeClaim as PvcDto,
    PodWrite, PvcCreate, StringMap,
};
use crane_core::rbac::Permission;
use k8s_openapi::api::apps::v1::Deployment;
use k8s_openapi::api::core::v1::PersistentVolumeClaim;
use kube::api::{Patch, PatchParams, PostParams};
use serde_json::{Map, Value, json};

use super::{Ctx, kube_err, object_name};
use crate::api::auth::Auth;
use crate::api::error::{ApiError, ApiResult};
use crate::state::AppState;

fn parse<T: serde::de::DeserializeOwned>(body: &[u8]) -> ApiResult<T> {
    crane_compat::input::parse_with(body, DEPLOYMENT_OPAQUE_KEYS).map_err(|e| ApiError::bad_request(e.to_string()))
}

/// `POST /api/kubernetes/{id}/namespaces/{ns}/deployments`: 200 with the deployment.
pub async fn create(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns)): Path<(i64, String)>,
    body: Bytes,
) -> ApiResult<Json<Deployment>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::Create).await?;
    ctx.namespace(&ns)?;
    let w: DeploymentWrite = parse(&body)?;
    object_name(&w.name)?;
    let pod = w.pod.clone().unwrap_or_default();
    let containers = pod.containers.clone().unwrap_or_default();
    if containers.is_empty() {
        return Err(ApiError::bad_request("A deployment needs at least one container"));
    }
    if containers.iter().any(|c| c.image.as_deref().is_none_or(|i| i.trim().is_empty())) {
        return Err(ApiError::bad_request("Every container needs an image"));
    }
    let selector = w.selector.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| {
        pod.labels
            .clone()
            .filter(|l| !l.is_empty())
            .unwrap_or_else(|| StringMap::from([("app".into(), w.name.clone())]))
    });
    let mut d = json!({
        "apiVersion": "apps/v1",
        "kind": "Deployment",
        "metadata": {"name": w.name, "namespace": ns},
        "spec": {
            "replicas": w.replicas.unwrap_or(1),
            "selector": {"matchLabels": selector},
            "template": {"metadata": {"labels": selector}, "spec": {"containers": []}},
        },
    });
    apply(&mut d, &w)?;
    let d: Deployment = serde_json::from_value(d).map_err(|e| ApiError::bad_request(e.to_string()))?;
    let d = ctx.api::<Deployment>(Some(&ns)).create(&PostParams::default(), &d).await.map_err(kube_err)?;
    tracing::info!(env = ctx.env.id, namespace = %ns, deployment = %w.name, "deployment created");
    Ok(Json(d))
}

/// `PUT /api/kubernetes/{id}/namespaces/{ns}/deployments/{name}`: merged onto the live
/// deployment; the selector is ignored. 200 with the deployment.
pub async fn update(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns, name)): Path<(i64, String, String)>,
    body: Bytes,
) -> ApiResult<Json<Deployment>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::Create).await?;
    ctx.namespace(&ns)?;
    object_name(&name)?;
    let w: DeploymentWrite = parse(&body)?;
    if !w.name.is_empty() && w.name != name {
        return Err(ApiError::bad_request("The payload name does not match the deployment"));
    }
    let api = ctx.api::<Deployment>(Some(&ns));
    // The controller bumps the resource version with every status change: merge again
    // onto a fresh copy a few times before answering 409.
    let mut attempt = 0;
    let d = loop {
        let live = api.get(&name).await.map_err(kube_err)?;
        let mut d = serde_json::to_value(&live).map_err(ApiError::internal)?;
        if let Some(m) = d["metadata"].as_object_mut() {
            m.remove("managedFields");
        }
        d.as_object_mut().map(|o| o.remove("status"));
        apply(&mut d, &w)?;
        let d: Deployment = serde_json::from_value(d).map_err(|e| ApiError::bad_request(e.to_string()))?;
        match api.replace(&name, &PostParams::default(), &d).await {
            Err(kube::Error::Api(s)) if s.code == 409 && attempt < 3 => attempt += 1,
            r => break r.map_err(kube_err)?,
        }
    };
    tracing::info!(env = ctx.env.id, namespace = %ns, deployment = %name, "deployment updated");
    Ok(Json(d))
}

/// `PATCH /api/kubernetes/{id}/namespaces/{ns}/deployments/{name}` `{annotations,
/// podAnnotations}`: adds or overwrites annotations; a pod annotation rolls the pods.
pub async fn annotate(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns, name)): Path<(i64, String, String)>,
    body: Bytes,
) -> ApiResult<Json<Deployment>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::Operate).await?;
    ctx.namespace(&ns)?;
    object_name(&name)?;
    let p: DeploymentPatch = parse(&body)?;
    if p.annotations.is_empty() && p.podannotations.is_empty() {
        return Err(ApiError::bad_request("No annotations to apply"));
    }
    p.annotations.keys().chain(p.podannotations.keys()).try_for_each(|k| annotation_key(k))?;
    let mut patch = json!({});
    if !p.annotations.is_empty() {
        patch["metadata"] = json!({"annotations": p.annotations});
    }
    if !p.podannotations.is_empty() {
        patch["spec"] = json!({"template": {"metadata": {"annotations": p.podannotations}}});
    }
    let api = ctx.api::<Deployment>(Some(&ns));
    let d = api.patch(&name, &PatchParams::default(), &Patch::Merge(&patch)).await.map_err(kube_err)?;
    Ok(Json(d))
}

/// `POST /api/kubernetes/{id}/namespaces/{ns}/persistent_volume_claims`: access mode
/// `ReadWriteOnce` unless given, cluster default storage class unless named.
pub async fn create_claim(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns)): Path<(i64, String)>,
    body: Bytes,
) -> ApiResult<Json<PvcDto>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::Create).await?;
    ctx.namespace(&ns)?;
    let p: PvcCreate = parse(&body)?;
    object_name(&p.name)?;
    if !super::namespaces::valid_quantity(&p.storage) || p.storage.trim().is_empty() {
        return Err(ApiError::bad_request("storage must be a Kubernetes quantity such as 1Gi"));
    }
    const MODES: [&str; 4] = ["ReadWriteOnce", "ReadOnlyMany", "ReadWriteMany", "ReadWriteOncePod"];
    let modes = if p.accessmodes.is_empty() { vec!["ReadWriteOnce".to_owned()] } else { p.accessmodes.clone() };
    if let Some(m) = modes.iter().find(|m| !MODES.contains(&m.as_str())) {
        return Err(ApiError::bad_request(format!("Unknown access mode {m}")));
    }
    if !p.volumemode.is_empty() && !["Filesystem", "Block"].contains(&p.volumemode.as_str()) {
        return Err(ApiError::bad_request("volumeMode must be Filesystem or Block"));
    }
    p.annotations.keys().chain(p.labels.keys()).try_for_each(|k| annotation_key(k))?;
    let mut spec = json!({"accessModes": modes, "resources": {"requests": {"storage": p.storage.trim()}}});
    if !p.storageclass.is_empty() {
        super::loose_name(&p.storageclass)?;
        spec["storageClassName"] = json!(p.storageclass);
    }
    if !p.volumemode.is_empty() {
        spec["volumeMode"] = json!(p.volumemode);
    }
    let claim = json!({
        "apiVersion": "v1",
        "kind": "PersistentVolumeClaim",
        "metadata": {"name": p.name, "namespace": ns, "labels": p.labels, "annotations": p.annotations},
        "spec": spec,
    });
    let claim: PersistentVolumeClaim =
        serde_json::from_value(claim).map_err(|e| ApiError::bad_request(e.to_string()))?;
    let c =
        ctx.api::<PersistentVolumeClaim>(Some(&ns)).create(&PostParams::default(), &claim).await.map_err(kube_err)?;
    tracing::info!(env = ctx.env.id, namespace = %ns, claim = %p.name, "volume claim created");
    Ok(Json(super::workloads::pvc_dto(&c, None, vec![])))
}

/// A label or annotation key: optional DNS prefix and `/`, then a name of at most 63
/// characters (alphanumerics, `-`, `_`, `.`, alphanumeric at both ends).
fn annotation_key(k: &str) -> ApiResult<()> {
    let bad = || ApiError::bad_request(format!("Invalid key {k:?}"));
    let (prefix, name) = match k.rsplit_once('/') {
        Some((p, n)) => (Some(p), n),
        None => (None, k),
    };
    if let Some(p) = prefix {
        super::loose_name(p).map_err(|_| bad())?;
    }
    let ok = !name.is_empty()
        && name.len() <= 63
        && name.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name.ends_with(|c: char| c.is_ascii_alphanumeric());
    if ok { Ok(()) } else { Err(bad()) }
}

/// Writes the payload's fields into the deployment JSON `d`.
fn apply(d: &mut Value, w: &DeploymentWrite) -> ApiResult<()> {
    for (key, map) in [("labels", &w.labels), ("annotations", &w.annotations)] {
        if let Some(m) = map {
            m.keys().try_for_each(|k| annotation_key(k))?;
            d["metadata"][key] = json!(m);
        }
    }
    if let Some(r) = w.replicas {
        if r < 0 {
            return Err(ApiError::bad_request("replicas cannot be negative"));
        }
        d["spec"]["replicas"] = json!(r);
    }
    let Some(pod) = &w.pod else { return Ok(()) };
    let selector = d["spec"]["selector"]["matchLabels"].as_object().cloned().unwrap_or_default();
    apply_pod(&mut d["spec"]["template"], pod, &selector)
}

fn apply_pod(t: &mut Value, pod: &PodWrite, selector: &Map<String, Value>) -> ApiResult<()> {
    if let Some(l) = &pod.labels {
        l.keys().try_for_each(|k| annotation_key(k))?;
        // The selector's labels must stay on the pods.
        let mut merged: Map<String, Value> = l.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
        merged.extend(selector.clone());
        t["metadata"]["labels"] = Value::Object(merged);
    }
    if let Some(a) = &pod.annotations {
        a.keys().try_for_each(|k| annotation_key(k))?;
        t["metadata"]["annotations"] = json!(a);
    }
    if let Some(vols) = &pod.volumes {
        let mut out: Vec<Value> = t["spec"]["volumes"]
            .as_array()
            .map(|v| v.iter().filter(|v| v.get("persistentVolumeClaim").is_none()).cloned().collect())
            .unwrap_or_default();
        for v in vols {
            object_name(&v.claimname)?;
            if out.iter().any(|o| o["name"] == v.name.as_str()) {
                return Err(ApiError::bad_request(format!("Volume {} is defined twice", v.name)));
            }
            out.push(json!({"name": v.name, "persistentVolumeClaim": {"claimName": v.claimname}}));
        }
        t["spec"]["volumes"] = json!(out);
    }
    if let Some(cs) = &pod.containers {
        if cs.is_empty() {
            return Err(ApiError::bad_request("A deployment needs at least one container"));
        }
        let live: Vec<Value> = t["spec"]["containers"].as_array().cloned().unwrap_or_default();
        let mut out = Vec::with_capacity(cs.len());
        for c in cs {
            super::loose_name(&c.name).map_err(|_| ApiError::bad_request("Every container needs a valid name"))?;
            if out.iter().any(|o: &Value| o["name"] == c.name.as_str()) {
                return Err(ApiError::bad_request(format!("Container {} is defined twice", c.name)));
            }
            let base = live.iter().find(|l| l["name"] == c.name.as_str()).cloned().unwrap_or_else(|| json!({}));
            out.push(container(base, c)?);
        }
        t["spec"]["containers"] = json!(out);
    }
    Ok(())
}

fn container(mut c: Value, w: &ContainerWrite) -> ApiResult<Value> {
    c["name"] = json!(w.name);
    if let Some(i) = w.image.as_deref().map(str::trim) {
        if i.is_empty() {
            return Err(ApiError::bad_request("Every container needs an image"));
        }
        c["image"] = json!(i);
    }
    if let Some(p) = &w.imagepullpolicy {
        if !["Always", "IfNotPresent", "Never"].contains(&p.as_str()) {
            return Err(ApiError::bad_request("imagePullPolicy must be Always, IfNotPresent or Never"));
        }
        c["imagePullPolicy"] = json!(p);
    }
    for (key, v) in [("command", &w.command), ("args", &w.args)] {
        if let Some(v) = v {
            c[key] = json!(v);
        }
    }
    if let Some(wd) = &w.workingdir {
        c["workingDir"] = json!(wd);
    }
    if let Some(env) = &w.env {
        let mut out = Vec::with_capacity(env.len());
        for e in env {
            if e.name.is_empty() {
                return Err(ApiError::bad_request("Environment variables need a name"));
            }
            out.push(match (&e.secret_ref, &e.value) {
                (Some(r), _) => {
                    object_name(&r.name)?;
                    json!({"name": e.name, "valueFrom": {"secretKeyRef": {"name": r.name, "key": r.key}}})
                }
                (None, v) => json!({"name": e.name, "value": v.clone().unwrap_or_default()}),
            });
        }
        c["env"] = json!(out);
    }
    if let Some(secrets) = &w.envfromsecrets {
        secrets.iter().try_for_each(|s| object_name(s))?;
        // Config map sources the forms do not model are kept.
        let mut out: Vec<Value> = c["envFrom"]
            .as_array()
            .map(|v| v.iter().filter(|e| e.get("secretRef").is_none()).cloned().collect())
            .unwrap_or_default();
        out.extend(secrets.iter().map(|s| json!({"secretRef": {"name": s}})));
        c["envFrom"] = json!(out);
    }
    if let Some(ports) = &w.ports {
        let mut out = Vec::with_capacity(ports.len());
        for p in ports {
            if !(1..=65535).contains(&p.containerport) {
                return Err(ApiError::bad_request("containerPort must be between 1 and 65535"));
            }
            let proto = if p.protocol.is_empty() { "TCP" } else { p.protocol.as_str() };
            if !["TCP", "UDP", "SCTP"].contains(&proto) {
                return Err(ApiError::bad_request("protocol must be TCP, UDP or SCTP"));
            }
            let mut port = json!({"containerPort": p.containerport, "protocol": proto});
            if !p.name.is_empty() {
                port["name"] = json!(p.name);
            }
            out.push(port);
        }
        c["ports"] = json!(out);
    }
    if let Some(r) = &w.resources {
        for (key, m) in [("limits", &r.limits), ("requests", &r.requests)] {
            if let Some((k, v)) = m.iter().find(|(_, v)| !super::namespaces::valid_quantity(v)) {
                return Err(ApiError::bad_request(format!("{key}.{k}: {v:?} is not a Kubernetes quantity")));
            }
        }
        c["resources"] = json!({"limits": r.limits, "requests": r.requests});
    }
    if let Some(mounts) = &w.volumemounts {
        let out: Vec<Value> = mounts
            .iter()
            .map(|m| {
                let mut v = json!({"name": m.name, "mountPath": m.mountpath, "readOnly": m.readonly});
                if !m.subpath.is_empty() {
                    v["subPath"] = json!(m.subpath);
                }
                v
            })
            .collect();
        c["volumeMounts"] = json!(out);
    }
    Ok(c)
}
