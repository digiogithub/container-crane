//! Applications (Deployments, StatefulSets, DaemonSets), pods, events and volumes.

use std::collections::{BTreeMap, BTreeSet};

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use crane_compat::kubernetes::{
    Application, Event as EventDto, EventObject, PersistentVolume as PvDto, PersistentVolumeClaim as PvcDto,
    StorageClass as ScDto, StringMap, VolumeInfo,
};
use crane_core::rbac::Permission;
use k8s_openapi::api::apps::v1::{DaemonSet, Deployment, StatefulSet};
use k8s_openapi::api::core::v1::{Event, PersistentVolume, PersistentVolumeClaim, Pod, PodTemplateSpec, Service};
use k8s_openapi::api::storage::v1::StorageClass;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::{LabelSelector, ObjectMeta};
use kube::Api;
use kube::api::ListParams;
use serde_json::Value;

use super::{Ctx, annotations, flag, kube_err, labels, object_name, ts};
use crate::api::auth::Auth;
use crate::api::error::{ApiError, ApiResult};
use crate::state::AppState;

type Q = Query<BTreeMap<String, String>>;

/// Label carrying the stack name of objects deployed by stacks.
const STACK_LABEL: &str = "crane.dev/stack";
/// Annotation carrying an application owner (a username).
const OWNER_ANNOTATION: &str = "crane.dev/owner";

/// An application with what is needed to join it with pods, services and volumes.
pub struct App {
    pub dto: Application,
    pub template_labels: StringMap,
    pub claims: BTreeSet<String>,
}

fn match_labels(s: Option<&LabelSelector>) -> StringMap {
    s.and_then(|s| s.match_labels.clone()).unwrap_or_default()
}

/// Whether every pair of `selector` is in `labels` (an empty selector matches nothing).
pub fn selects(selector: &StringMap, labels: &StringMap) -> bool {
    !selector.is_empty() && selector.iter().all(|(k, v)| labels.get(k) == Some(v))
}

fn app(
    kind: &str,
    meta: &ObjectMeta,
    template: Option<&PodTemplateSpec>,
    selector: StringMap,
    desired: i32,
    ready: i32,
) -> App {
    let spec = template.and_then(|t| t.spec.as_ref());
    let containers: Vec<Value> =
        spec.map(|s| s.containers.iter().filter_map(|c| serde_json::to_value(c).ok()).collect()).unwrap_or_default();
    let image = spec.and_then(|s| s.containers.first()).and_then(|c| c.image.clone()).unwrap_or_default();
    let claims = spec
        .and_then(|s| s.volumes.as_ref())
        .map(|v| v.iter().filter_map(|v| v.persistent_volume_claim.as_ref().map(|c| c.claim_name.clone())).collect())
        .unwrap_or_default();
    let labels_ = labels(meta);
    let annotations_ = annotations(meta);
    let uid = meta.uid.clone().unwrap_or_default();
    let ns = meta.namespace.clone().unwrap_or_default();
    App {
        dto: Application {
            id: uid.clone(),
            uid,
            name: meta.name.clone().unwrap_or_default(),
            resource_pool: ns.clone(),
            namespace: ns,
            kind: kind.into(),
            application_type: kind.into(),
            deployment_type: if kind == "DaemonSet" { "Global" } else { "Replicated" }.into(),
            image,
            containers,
            creation_date: ts(meta.creation_timestamp.as_ref()),
            application_owner: annotations_.get(OWNER_ANNOTATION).cloned().unwrap_or_default(),
            stack_name: labels_.get(STACK_LABEL).cloned().unwrap_or_default(),
            labels: labels_,
            annotations: annotations_,
            match_labels: selector,
            status: if ready >= desired { "Ready" } else { "Not ready" }.into(),
            running_pods_count: ready.into(),
            total_pods_count: desired.into(),
            ..Default::default()
        },
        template_labels: template.and_then(|t| t.metadata.as_ref()).map(labels).unwrap_or_default(),
        claims,
    }
}

pub fn from_deployment(d: &Deployment) -> App {
    let spec = d.spec.as_ref();
    let st = d.status.as_ref();
    app(
        "Deployment",
        &d.metadata,
        spec.map(|s| &s.template),
        match_labels(spec.map(|s| &s.selector)),
        spec.and_then(|s| s.replicas).unwrap_or(1),
        st.and_then(|s| s.ready_replicas).unwrap_or(0),
    )
}

pub fn from_statefulset(d: &StatefulSet) -> App {
    let spec = d.spec.as_ref();
    let st = d.status.as_ref();
    app(
        "StatefulSet",
        &d.metadata,
        spec.map(|s| &s.template),
        match_labels(spec.map(|s| &s.selector)),
        spec.and_then(|s| s.replicas).unwrap_or(1),
        st.and_then(|s| s.ready_replicas).unwrap_or(0),
    )
}

pub fn from_daemonset(d: &DaemonSet) -> App {
    let spec = d.spec.as_ref();
    let st = d.status.as_ref();
    app(
        "DaemonSet",
        &d.metadata,
        spec.map(|s| &s.template),
        match_labels(spec.map(|s| &s.selector)),
        st.map(|s| s.desired_number_scheduled).unwrap_or(0),
        st.map(|s| s.number_ready).unwrap_or(0),
    )
}

/// Every application the caller sees in `ns` (or everywhere).
pub async fn load(ctx: &Ctx, ns: Option<&str>) -> ApiResult<Vec<App>> {
    let lp = ListParams::default();
    let mut apps: Vec<App> = ctx.list::<Deployment>(ns, &lp).await?.iter().map(from_deployment).collect();
    apps.extend(ctx.list::<StatefulSet>(ns, &lp).await?.iter().map(from_statefulset));
    apps.extend(ctx.list::<DaemonSet>(ns, &lp).await?.iter().map(from_daemonset));
    Ok(apps)
}

/// Fills the first Service selecting each application.
pub fn attach_services(apps: &mut [App], services: &[Service]) {
    for a in apps {
        let svc = services.iter().find(|s| {
            s.metadata.namespace.as_deref() == Some(a.dto.namespace.as_str())
                && s.spec.as_ref().and_then(|p| p.selector.as_ref()).is_some_and(|sel| selects(sel, &a.template_labels))
        });
        if let Some(s) = svc {
            a.dto.service_name = s.metadata.name.clone().unwrap_or_default();
            a.dto.service_id = s.metadata.uid.clone().unwrap_or_default();
            a.dto.service_type = s.spec.as_ref().and_then(|p| p.type_.clone()).unwrap_or_default();
        }
    }
}

async fn applications_of(ctx: &Ctx, q: &BTreeMap<String, String>) -> ApiResult<Vec<Application>> {
    let ns = q.get("namespace").filter(|n| !n.is_empty()).map(String::as_str);
    if let Some(n) = ns {
        ctx.namespace(n)?;
    }
    let mut apps = load(ctx, ns).await?;
    if let Some(node) = q.get("nodeName").filter(|n| !n.is_empty()) {
        object_name(node)?;
        let pods = ctx.list::<Pod>(ns, &ListParams::default().fields(&format!("spec.nodeName={node}"))).await?;
        apps.retain(|a| {
            pods.iter().any(|p| {
                p.metadata.namespace.as_deref() == Some(a.dto.namespace.as_str())
                    && selects(&a.dto.match_labels, &labels(&p.metadata))
            })
        });
    }
    let services = ctx.list::<Service>(ns, &ListParams::default()).await?;
    attach_services(&mut apps, &services);
    Ok(apps.into_iter().map(|a| a.dto).collect())
}

/// `GET /api/kubernetes/{id}/applications` (`namespace`, `nodeName`).
pub async fn applications(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    Query(q): Q,
) -> ApiResult<Json<Vec<Application>>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    Ok(Json(applications_of(&ctx, &q).await?))
}

/// `GET /api/kubernetes/{id}/applications/count` (`namespace`, `nodeName`).
pub async fn count_applications(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    Query(q): Q,
) -> ApiResult<Json<usize>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    Ok(Json(applications_of(&ctx, &q).await?.len()))
}

async fn pod_list(ctx: &Ctx, ns: Option<&str>, q: &BTreeMap<String, String>) -> ApiResult<Json<Value>> {
    let mut lp = ListParams::default();
    if let Some(l) = q.get("labelSelector").filter(|s| !s.is_empty()) {
        lp = lp.labels(l);
    }
    if let Some(f) = q.get("fieldSelector").filter(|s| !s.is_empty()) {
        lp = lp.fields(f);
    }
    let items = ctx.list::<Pod>(ns, &lp).await?;
    Ok(Json(serde_json::json!({"apiVersion": "v1", "kind": "PodList", "metadata": {}, "items": items})))
}

/// `GET /api/kubernetes/{id}/pods` (`labelSelector`, `fieldSelector`): a PodList.
pub async fn pods(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    Query(q): Q,
) -> ApiResult<Json<Value>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    pod_list(&ctx, None, &q).await
}

/// `GET /api/kubernetes/{id}/namespaces/{ns}/pods`.
pub async fn ns_pods(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns)): Path<(i64, String)>,
    Query(q): Q,
) -> ApiResult<Json<Value>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    ctx.namespace(&ns)?;
    pod_list(&ctx, Some(&ns), &q).await
}

/// `DELETE /api/kubernetes/{id}/namespaces/{ns}/pods/{name}`.
pub async fn delete_pod(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns, name)): Path<(i64, String, String)>,
) -> ApiResult<StatusCode> {
    let ctx = Ctx::new(&state, &auth, id, Permission::Delete).await?;
    ctx.namespace(&ns)?;
    object_name(&name)?;
    ctx.api::<Pod>(Some(&ns)).delete(&name, &Default::default()).await.map_err(kube_err)?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn event_dto(e: &Event) -> EventDto {
    let o = &e.involved_object;
    EventDto {
        uid: e.metadata.uid.clone().unwrap_or_default(),
        name: e.metadata.name.clone().unwrap_or_default(),
        namespace: e.metadata.namespace.clone().unwrap_or_default(),
        kind: "Event".into(),
        event_type: e.type_.clone().unwrap_or_default(),
        reason: e.reason.clone().unwrap_or_default(),
        message: e.message.clone().unwrap_or_default(),
        count: e.count.map(i64::from).unwrap_or(1),
        event_time: e.event_time.as_ref().map(|t| t.0.to_string()).unwrap_or_default(),
        first_timestamp: ts(e.first_timestamp.as_ref()),
        last_timestamp: ts(e.last_timestamp.as_ref()),
        involved_object: EventObject {
            kind: o.kind.clone().unwrap_or_default(),
            name: o.name.clone().unwrap_or_default(),
            namespace: o.namespace.clone().unwrap_or_default(),
            uid: o.uid.clone().unwrap_or_default(),
        },
    }
}

async fn event_list(ctx: &Ctx, ns: Option<&str>, q: &BTreeMap<String, String>) -> ApiResult<Json<Vec<EventDto>>> {
    let mut lp = ListParams::default();
    if let Some(uid) = q.get("resourceId").filter(|s| !s.is_empty()) {
        if !uid.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Err(ApiError::bad_request("Invalid resourceId"));
        }
        lp = lp.fields(&format!("involvedObject.uid={uid}"));
    }
    Ok(Json(ctx.list::<Event>(ns, &lp).await?.iter().map(event_dto).collect()))
}

/// `GET /api/kubernetes/{id}/events` (`resourceId`: involved object UID).
pub async fn events(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    Query(q): Q,
) -> ApiResult<Json<Vec<EventDto>>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    event_list(&ctx, None, &q).await
}

/// `GET /api/kubernetes/{id}/namespaces/{ns}/events`.
pub async fn ns_events(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns)): Path<(i64, String)>,
    Query(q): Q,
) -> ApiResult<Json<Vec<EventDto>>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    ctx.namespace(&ns)?;
    event_list(&ctx, Some(&ns), &q).await
}

/// Bytes of a Kubernetes quantity (`1Gi`, `500M`, `1e3`); `None` when not parseable.
pub fn quantity_bytes(q: &str) -> Option<i64> {
    let q = q.trim();
    let end = q.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(q.len());
    let (num, suffix) = q.split_at(end);
    let n: f64 = num.parse().ok()?;
    let mult: f64 = match suffix {
        "" => 1.0,
        "k" => 1e3,
        "M" => 1e6,
        "G" => 1e9,
        "T" => 1e12,
        "P" => 1e15,
        "E" => 1e18,
        "Ki" => 1024.0,
        "Mi" => 1024f64.powi(2),
        "Gi" => 1024f64.powi(3),
        "Ti" => 1024f64.powi(4),
        "Pi" => 1024f64.powi(5),
        "Ei" => 1024f64.powi(6),
        "m" => 1e-3,
        s if s.starts_with(['e', 'E']) => 10f64.powi(s[1..].parse().ok()?),
        _ => return None,
    };
    let v = (n * mult).round();
    (v.is_finite() && v < i64::MAX as f64).then_some(v as i64)
}

fn enum_text<T: serde::Serialize>(v: Option<&T>) -> String {
    v.and_then(|v| serde_json::to_value(v).ok()).and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default()
}

pub fn storage_class_dto(s: &StorageClass) -> ScDto {
    ScDto {
        name: s.metadata.name.clone().unwrap_or_default(),
        provisioner: s.provisioner.clone(),
        reclaim_policy: s.reclaim_policy.clone().unwrap_or_else(|| "Delete".into()),
        allow_volume_expansion: s.allow_volume_expansion.unwrap_or(false),
        is_default: annotations(&s.metadata)
            .get("storageclass.kubernetes.io/is-default-class")
            .is_some_and(|v| v == "true"),
        parameters: s.parameters.clone().unwrap_or_default(),
        labels: labels(&s.metadata),
        annotations: annotations(&s.metadata),
        mount_options: s.mount_options.clone().unwrap_or_default(),
        creation_date: ts(s.metadata.creation_timestamp.as_ref()),
    }
}

pub fn pv_dto(p: &PersistentVolume) -> PvDto {
    let spec = p.spec.as_ref();
    PvDto {
        name: p.metadata.name.clone().unwrap_or_default(),
        labels: labels(&p.metadata),
        annotations: annotations(&p.metadata),
        access_modes: spec.and_then(|s| s.access_modes.clone()).unwrap_or_default(),
        capacity: spec.and_then(|s| s.capacity.as_ref()).and_then(|c| serde_json::to_value(c).ok()).unwrap_or_default(),
        claim_ref: spec
            .and_then(|s| s.claim_ref.as_ref())
            .and_then(|c| serde_json::to_value(c).ok())
            .unwrap_or_default(),
        storage_class_name: spec.and_then(|s| s.storage_class_name.clone()).unwrap_or_default(),
        persistent_volume_reclaim_policy: enum_text(spec.and_then(|s| s.persistent_volume_reclaim_policy.as_ref())),
        volume_mode: enum_text(spec.and_then(|s| s.volume_mode.as_ref())),
        status: enum_text(p.status.as_ref().and_then(|s| s.phase.as_ref())),
        creation_date: ts(p.metadata.creation_timestamp.as_ref()),
    }
}

pub fn pvc_dto(c: &PersistentVolumeClaim, class: Option<&StorageClass>, owners: Vec<Application>) -> PvcDto {
    let spec = c.spec.as_ref();
    let requests = spec.and_then(|s| s.resources.as_ref()).and_then(|r| r.requests.as_ref());
    let storage = requests.and_then(|r| r.get("storage")).map(|q| q.0.clone()).unwrap_or_default();
    PvcDto {
        id: c.metadata.uid.clone().unwrap_or_default(),
        name: c.metadata.name.clone().unwrap_or_default(),
        namespace: c.metadata.namespace.clone().unwrap_or_default(),
        labels: labels(&c.metadata),
        access_modes: spec.and_then(|s| s.access_modes.clone()).unwrap_or_default(),
        phase: enum_text(c.status.as_ref().and_then(|s| s.phase.as_ref())),
        storage_class: spec.and_then(|s| s.storage_class_name.clone()).unwrap_or_default(),
        storage: quantity_bytes(&storage).unwrap_or(0),
        storage_request: storage,
        resources_requests: requests.and_then(|r| serde_json::to_value(r).ok()).unwrap_or_default(),
        volume_mode: enum_text(spec.and_then(|s| s.volume_mode.as_ref())),
        volume_name: spec.and_then(|s| s.volume_name.clone()).unwrap_or_default(),
        creation_date: ts(c.metadata.creation_timestamp.as_ref()),
        allow_volume_expansion: class.and_then(|s| s.allow_volume_expansion).unwrap_or(false),
        owning_applications: owners,
    }
}

/// Volume view of claims in `ns` (or everywhere), keyed `namespace/name`.
async fn volume_map(ctx: &Ctx, ns: Option<&str>, with_apps: bool) -> ApiResult<BTreeMap<String, VolumeInfo>> {
    let lp = ListParams::default();
    let claims = ctx.list::<PersistentVolumeClaim>(ns, &lp).await?;
    let pvs = Api::<PersistentVolume>::all(ctx.client.clone()).list(&lp).await.map_err(kube_err)?.items;
    let classes = Api::<StorageClass>::all(ctx.client.clone()).list(&lp).await.map_err(kube_err)?.items;
    let apps = if with_apps { load(ctx, ns).await? } else { vec![] };
    let mut out = BTreeMap::new();
    for c in &claims {
        let cns = c.metadata.namespace.clone().unwrap_or_default();
        let name = c.metadata.name.clone().unwrap_or_default();
        let spec = c.spec.as_ref();
        let class_name = spec.and_then(|s| s.storage_class_name.as_deref());
        let class = classes.iter().find(|s| s.metadata.name.as_deref() == class_name);
        let pv_name = spec.and_then(|s| s.volume_name.as_deref());
        let pv = pv_name.and_then(|n| pvs.iter().find(|p| p.metadata.name.as_deref() == Some(n)));
        let owners =
            apps.iter().filter(|a| a.dto.namespace == cns && a.claims.contains(&name)).map(|a| a.dto.clone()).collect();
        out.insert(
            format!("{cns}/{name}"),
            VolumeInfo {
                persistent_volume_claim: pvc_dto(c, class, owners),
                persistent_volume: pv.map(pv_dto),
                storage_class: class.map(storage_class_dto),
            },
        );
    }
    Ok(out)
}

/// `GET /api/kubernetes/{id}/volumes` (`withApplications`).
pub async fn volumes(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    Query(q): Q,
) -> ApiResult<Json<BTreeMap<String, VolumeInfo>>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    Ok(Json(volume_map(&ctx, None, flag(&q, "withApplications")).await?))
}

/// `GET /api/kubernetes/{id}/volumes/count`.
pub async fn count_volumes(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<Json<usize>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    Ok(Json(ctx.list::<PersistentVolumeClaim>(None, &ListParams::default()).await?.len()))
}

/// `GET /api/kubernetes/{id}/namespaces/{ns}/volumes` (`withApplications`).
pub async fn ns_volumes(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns)): Path<(i64, String)>,
    Query(q): Q,
) -> ApiResult<Json<BTreeMap<String, VolumeInfo>>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    ctx.namespace(&ns)?;
    Ok(Json(volume_map(&ctx, Some(&ns), flag(&q, "withApplications")).await?))
}

/// `GET /api/kubernetes/{id}/volumes/{ns}/{name}`.
pub async fn volume(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns, name)): Path<(i64, String, String)>,
) -> ApiResult<Json<VolumeInfo>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    ctx.namespace(&ns)?;
    object_name(&name)?;
    let mut all = volume_map(&ctx, Some(&ns), true).await?;
    all.remove(&format!("{ns}/{name}")).map(Json).ok_or_else(|| ApiError::not_found("Volume not found"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use k8s_openapi::api::apps::v1::{DeploymentSpec, DeploymentStatus};
    use k8s_openapi::api::core::v1::{Container, PersistentVolumeClaimVolumeSource, PodSpec, ServiceSpec, Volume};

    fn deployment() -> Deployment {
        let sel: StringMap = [("app".to_owned(), "web".to_owned())].into();
        Deployment {
            metadata: ObjectMeta {
                name: Some("web".into()),
                namespace: Some("apps".into()),
                uid: Some("d1".into()),
                labels: Some([(STACK_LABEL.to_owned(), "shop".to_owned())].into()),
                ..Default::default()
            },
            spec: Some(DeploymentSpec {
                replicas: Some(2),
                selector: LabelSelector { match_labels: Some(sel.clone()), ..Default::default() },
                template: PodTemplateSpec {
                    metadata: Some(ObjectMeta { labels: Some(sel), ..Default::default() }),
                    spec: Some(PodSpec {
                        containers: vec![Container {
                            name: "web".into(),
                            image: Some("nginx:1".into()),
                            ..Default::default()
                        }],
                        volumes: Some(vec![Volume {
                            name: "data".into(),
                            persistent_volume_claim: Some(PersistentVolumeClaimVolumeSource {
                                claim_name: "web-data".into(),
                                ..Default::default()
                            }),
                            ..Default::default()
                        }]),
                        ..Default::default()
                    }),
                },
                ..Default::default()
            }),
            status: Some(DeploymentStatus { ready_replicas: Some(1), ..Default::default() }),
        }
    }

    #[test]
    fn application_fields() {
        let a = from_deployment(&deployment());
        assert_eq!(
            (a.dto.kind.as_str(), a.dto.deployment_type.as_str(), a.dto.image.as_str()),
            ("Deployment", "Replicated", "nginx:1")
        );
        assert_eq!((a.dto.running_pods_count, a.dto.total_pods_count, a.dto.status.as_str()), (1, 2, "Not ready"));
        assert_eq!(a.dto.stack_name, "shop");
        assert!(a.claims.contains("web-data"));
        let mut apps = vec![a];
        let svc = Service {
            metadata: ObjectMeta { name: Some("web".into()), namespace: Some("apps".into()), ..Default::default() },
            spec: Some(ServiceSpec {
                selector: Some([("app".to_owned(), "web".to_owned())].into()),
                type_: Some("ClusterIP".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        attach_services(&mut apps, &[svc]);
        assert_eq!((apps[0].dto.service_name.as_str(), apps[0].dto.service_type.as_str()), ("web", "ClusterIP"));
        assert!(!selects(&StringMap::new(), &apps[0].template_labels));
    }

    #[test]
    fn quantities_in_bytes() {
        assert_eq!(quantity_bytes("1Gi"), Some(1 << 30));
        assert_eq!(quantity_bytes("500M"), Some(500_000_000));
        assert_eq!(quantity_bytes("10"), Some(10));
        assert_eq!(quantity_bytes("1e3"), Some(1000));
        assert_eq!(quantity_bytes("x"), None);
        assert_eq!(quantity_bytes("1Xi"), None);
    }
}
