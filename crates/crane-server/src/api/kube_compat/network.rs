//! Services, Ingresses and IngressClasses.

use std::collections::BTreeMap;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use crane_compat::kubernetes::{
    IngressClass as ClassDto, IngressInfo, IngressPath, IngressTls, IngressWrite, ServiceInfo, ServiceIngress,
    ServicePort as PortDto, ServiceWrite,
};
use crane_core::rbac::Permission;
use k8s_openapi::api::core::v1::{Service, ServicePort, ServiceSpec};
use k8s_openapi::api::networking::v1::{
    HTTPIngressPath, HTTPIngressRuleValue, Ingress, IngressBackend, IngressClass, IngressRule, IngressServiceBackend,
    IngressSpec, IngressTLS, ServiceBackendPort,
};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use k8s_openapi::apimachinery::pkg::util::intstr::IntOrString;
use kube::Api;
use kube::api::{ListParams, PostParams};
use serde_json::Value;

use super::workloads::{load, selects};
use super::{
    Ctx, annotations, delete_namespaced, flag, kube_err, labels, object_name, parse_kube, parse_namespaced, ts,
};
use crate::api::auth::Auth;
use crate::api::error::{ApiError, ApiResult};
use crate::state::AppState;

type Q = Query<BTreeMap<String, String>>;

fn int_or_string(v: &IntOrString) -> String {
    match v {
        IntOrString::Int(i) => i.to_string(),
        IntOrString::String(s) => s.clone(),
    }
}

pub fn service_dto(s: &Service) -> ServiceInfo {
    let spec = s.spec.as_ref();
    ServiceInfo {
        uid: s.metadata.uid.clone().unwrap_or_default(),
        name: s.metadata.name.clone().unwrap_or_default(),
        namespace: s.metadata.namespace.clone().unwrap_or_default(),
        annotations: annotations(&s.metadata),
        labels: labels(&s.metadata),
        kind: spec.and_then(|p| p.type_.clone()).unwrap_or_else(|| "ClusterIP".into()),
        ports: spec
            .and_then(|p| p.ports.as_ref())
            .map(|ports| {
                ports
                    .iter()
                    .map(|p| PortDto {
                        name: p.name.clone().unwrap_or_default(),
                        node_port: p.node_port.map(i64::from).unwrap_or(0),
                        port: p.port.into(),
                        protocol: p.protocol.clone().unwrap_or_else(|| "TCP".into()),
                        target_port: p.target_port.as_ref().map(int_or_string).unwrap_or_else(|| p.port.to_string()),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        selector: spec.and_then(|p| p.selector.clone()).unwrap_or_default(),
        cluster_ips: spec.and_then(|p| p.cluster_ips.clone()).unwrap_or_default(),
        external_ips: spec.and_then(|p| p.external_ips.clone()).unwrap_or_default(),
        external_name: spec.and_then(|p| p.external_name.clone()).unwrap_or_default(),
        ingress_status: s
            .status
            .as_ref()
            .and_then(|st| st.load_balancer.as_ref())
            .and_then(|lb| lb.ingress.as_ref())
            .map(|i| {
                i.iter()
                    .map(|i| ServiceIngress {
                        hostname: i.hostname.clone().unwrap_or_default(),
                        ip: i.ip.clone().unwrap_or_default(),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        allocate_load_balancer_node_ports: spec.and_then(|p| p.allocate_load_balancer_node_ports).unwrap_or(false),
        creation_date: ts(s.metadata.creation_timestamp.as_ref()),
        applications: vec![],
    }
}

fn target_port(v: &Value, port: i64) -> ApiResult<Option<IntOrString>> {
    let to_i32 = |n: i64| i32::try_from(n).map_err(|_| ApiError::bad_request("Invalid target port"));
    Ok(match v {
        Value::Null => (port > 0).then(|| to_i32(port)).transpose()?.map(IntOrString::Int),
        Value::Number(n) => Some(IntOrString::Int(to_i32(n.as_i64().unwrap_or(-1))?)),
        Value::String(s) if s.is_empty() => (port > 0).then(|| to_i32(port)).transpose()?.map(IntOrString::Int),
        Value::String(s) => match s.parse::<i64>() {
            Ok(n) => Some(IntOrString::Int(to_i32(n)?)),
            Err(_) => Some(IntOrString::String(s.clone())),
        },
        _ => return Err(ApiError::bad_request("Invalid target port")),
    })
}

/// The Service spec described by a compatible payload.
pub fn service_spec(p: &ServiceWrite) -> ApiResult<ServiceSpec> {
    let kind = if p.kind.is_empty() { "ClusterIP".to_owned() } else { p.kind.clone() };
    if !matches!(kind.as_str(), "ClusterIP" | "NodePort" | "LoadBalancer" | "ExternalName") {
        return Err(ApiError::bad_request(format!("Unknown service type {kind}")));
    }
    let mut ports = Vec::with_capacity(p.ports.len());
    for sp in &p.ports {
        let port =
            i32::try_from(sp.port).ok().filter(|p| *p > 0).ok_or_else(|| ApiError::bad_request("Invalid port"))?;
        let node_port = i32::try_from(sp.nodeport).ok().filter(|n| *n > 0 && kind != "ClusterIP");
        ports.push(ServicePort {
            name: Some(sp.name.clone()).filter(|n| !n.is_empty()),
            port,
            node_port,
            protocol: Some(if sp.protocol.is_empty() { "TCP".into() } else { sp.protocol.to_uppercase() }),
            target_port: target_port(&sp.targetport, sp.port)?,
            ..Default::default()
        });
    }
    Ok(ServiceSpec {
        type_: Some(kind.clone()),
        ports: Some(ports).filter(|p| !p.is_empty()),
        selector: Some(p.selector.clone()).filter(|s| !s.is_empty()),
        external_ips: Some(p.externalips.clone()).filter(|s| !s.is_empty()),
        external_name: Some(p.externalname.clone()).filter(|s| !s.is_empty() && kind == "ExternalName"),
        ..Default::default()
    })
}

async fn services(ctx: &Ctx, ns: Option<&str>, with_apps: bool) -> ApiResult<Vec<ServiceInfo>> {
    let items = ctx.list::<Service>(ns, &ListParams::default()).await?;
    let apps = if with_apps { load(ctx, ns).await? } else { vec![] };
    Ok(items
        .iter()
        .map(|s| {
            let mut dto = service_dto(s);
            dto.applications = apps
                .iter()
                .filter(|a| a.dto.namespace == dto.namespace && selects(&dto.selector, &a.template_labels))
                .map(|a| a.dto.clone())
                .collect();
            dto
        })
        .collect())
}

/// `GET /api/kubernetes/{id}/services` (`withApplications`).
pub async fn list_services(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    Query(q): Q,
) -> ApiResult<Json<Vec<ServiceInfo>>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    Ok(Json(services(&ctx, None, flag(&q, "withApplications")).await?))
}

/// `GET /api/kubernetes/{id}/services/count`.
pub async fn count_services(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<Json<usize>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    Ok(Json(ctx.list::<Service>(None, &ListParams::default()).await?.len()))
}

/// `GET /api/kubernetes/{id}/namespaces/{ns}/services` (`withApplications`).
pub async fn list_ns_services(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns)): Path<(i64, String)>,
    Query(q): Q,
) -> ApiResult<Json<Vec<ServiceInfo>>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    ctx.namespace(&ns)?;
    Ok(Json(services(&ctx, Some(&ns), flag(&q, "withApplications")).await?))
}

/// `POST /api/kubernetes/{id}/namespaces/{ns}/services`.
pub async fn create_service(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns)): Path<(i64, String)>,
    body: Bytes,
) -> ApiResult<StatusCode> {
    let ctx = Ctx::new(&state, &auth, id, Permission::Create).await?;
    ctx.namespace(&ns)?;
    let p: ServiceWrite = parse_kube(&body)?;
    object_name(&p.name)?;
    let svc = Service {
        metadata: ObjectMeta {
            name: Some(p.name.clone()),
            namespace: Some(ns.clone()),
            labels: Some(p.labels.clone()).filter(|m| !m.is_empty()),
            annotations: Some(p.annotations.clone()).filter(|m| !m.is_empty()),
            ..Default::default()
        },
        spec: Some(service_spec(&p)?),
        ..Default::default()
    };
    ctx.api::<Service>(Some(&ns)).create(&PostParams::default(), &svc).await.map_err(kube_err)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /api/kubernetes/{id}/namespaces/{ns}/services` (name in the body): replaces
/// type, ports, selector, labels and annotations; cluster IPs are kept.
pub async fn update_service(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns)): Path<(i64, String)>,
    body: Bytes,
) -> ApiResult<StatusCode> {
    let ctx = Ctx::new(&state, &auth, id, Permission::Create).await?;
    ctx.namespace(&ns)?;
    let p: ServiceWrite = parse_kube(&body)?;
    object_name(&p.name)?;
    let api = ctx.api::<Service>(Some(&ns));
    let mut cur = api.get(&p.name).await.map_err(kube_err)?;
    let want = service_spec(&p)?;
    let spec = cur.spec.get_or_insert_with(Default::default);
    spec.type_ = want.type_;
    spec.ports = want.ports;
    spec.selector = want.selector;
    spec.external_ips = want.external_ips;
    spec.external_name = want.external_name;
    cur.metadata.labels = Some(p.labels);
    cur.metadata.annotations = Some(p.annotations);
    api.replace(&p.name, &PostParams::default(), &cur).await.map_err(kube_err)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/kubernetes/{id}/services/delete` with `{"namespace": ["name"]}`.
pub async fn delete_services(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<StatusCode> {
    let ctx = Ctx::new(&state, &auth, id, Permission::Delete).await?;
    let items = parse_namespaced(&ctx, &body)?;
    delete_namespaced::<Service>(&ctx, &items).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The ingress view; `services` (when known) fills `HasService`, `controllers` maps
/// class names to controllers.
pub fn ingress_dto(i: &Ingress, services: Option<&[Service]>, controllers: &BTreeMap<String, String>) -> IngressInfo {
    let spec = i.spec.as_ref();
    let ns = i.metadata.namespace.clone().unwrap_or_default();
    let name = i.metadata.name.clone().unwrap_or_default();
    let class = spec
        .and_then(|s| s.ingress_class_name.clone())
        .or_else(|| annotations(&i.metadata).get("kubernetes.io/ingress.class").cloned())
        .unwrap_or_default();
    let mut hosts = vec![];
    let mut paths = vec![];
    for rule in spec.and_then(|s| s.rules.as_ref()).into_iter().flatten() {
        let host = rule.host.clone().unwrap_or_default();
        if !hosts.contains(&host) {
            hosts.push(host.clone());
        }
        for p in rule.http.iter().flat_map(|h| h.paths.iter()) {
            let svc = p.backend.service.as_ref();
            let svc_name = svc.map(|s| s.name.clone()).unwrap_or_default();
            let port = svc.and_then(|s| s.port.as_ref());
            paths.push(IngressPath {
                ingress_name: name.clone(),
                host: host.clone(),
                path: p.path.clone().unwrap_or_default(),
                path_type: p.path_type.clone(),
                port: port.and_then(|p| p.number).map(i64::from).unwrap_or(0),
                port_name: port.and_then(|p| p.name.clone()).unwrap_or_default(),
                has_service: services.is_none_or(|all| {
                    all.iter().any(|s| {
                        s.metadata.namespace.as_deref() == Some(ns.as_str())
                            && s.metadata.name.as_deref() == Some(svc_name.as_str())
                    })
                }),
                service_name: svc_name,
            });
        }
    }
    IngressInfo {
        uid: i.metadata.uid.clone().unwrap_or_default(),
        kind: controllers.get(&class).cloned().unwrap_or_default(),
        class_name: class,
        annotations: annotations(&i.metadata),
        labels: labels(&i.metadata),
        hosts,
        paths,
        tls: spec
            .and_then(|s| s.tls.as_ref())
            .map(|t| {
                t.iter()
                    .map(|t| IngressTls {
                        hosts: t.hosts.clone().unwrap_or_default(),
                        secret_name: t.secret_name.clone().unwrap_or_default(),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        creation_date: ts(i.metadata.creation_timestamp.as_ref()),
        namespace: ns,
        name,
    }
}

/// The Ingress spec described by a compatible payload: one rule per host, in order.
pub fn ingress_spec(p: &IngressWrite) -> ApiResult<IngressSpec> {
    let mut rules: Vec<IngressRule> = vec![];
    let rule_for = |rules: &mut Vec<IngressRule>, host: &str| -> usize {
        let h = Some(host.to_owned()).filter(|h| !h.is_empty());
        match rules.iter().position(|r| r.host == h) {
            Some(i) => i,
            None => {
                rules.push(IngressRule { host: h, http: None });
                rules.len() - 1
            }
        }
    };
    for path in &p.paths {
        object_name(&path.servicename)?;
        let port = if path.port > 0 {
            let n = i32::try_from(path.port).map_err(|_| ApiError::bad_request("Invalid port"))?;
            ServiceBackendPort { number: Some(n), name: None }
        } else if !path.portname.is_empty() {
            ServiceBackendPort { number: None, name: Some(path.portname.clone()) }
        } else {
            return Err(ApiError::bad_request(format!("Path {} needs a service port", path.path)));
        };
        let i = rule_for(&mut rules, &path.host);
        let http = rules[i].http.get_or_insert_with(|| HTTPIngressRuleValue { paths: vec![] });
        http.paths.push(HTTPIngressPath {
            path: Some(if path.path.is_empty() { "/".into() } else { path.path.clone() }),
            path_type: if path.pathtype.is_empty() { "Prefix".into() } else { path.pathtype.clone() },
            backend: IngressBackend {
                service: Some(IngressServiceBackend { name: path.servicename.clone(), port: Some(port) }),
                ..Default::default()
            },
        });
    }
    for h in p.hosts.iter().filter(|h| !h.is_empty()) {
        rule_for(&mut rules, h);
    }
    let tls: Vec<IngressTLS> = p
        .tls
        .iter()
        .map(|t| IngressTLS {
            hosts: Some(t.hosts.clone()).filter(|h| !h.is_empty()),
            secret_name: Some(t.secretname.clone()).filter(|s| !s.is_empty()),
        })
        .collect();
    Ok(IngressSpec {
        ingress_class_name: Some(p.classname.clone()).filter(|c| !c.is_empty()),
        rules: Some(rules).filter(|r| !r.is_empty()),
        tls: Some(tls).filter(|t| !t.is_empty()),
        ..Default::default()
    })
}

async fn controllers(ctx: &Ctx) -> ApiResult<BTreeMap<String, String>> {
    let classes =
        Api::<IngressClass>::all(ctx.client.clone()).list(&ListParams::default()).await.map_err(kube_err)?.items;
    Ok(classes
        .into_iter()
        .filter_map(|c| Some((c.metadata.name?, c.spec.and_then(|s| s.controller).unwrap_or_default())))
        .collect())
}

async fn ingresses(ctx: &Ctx, ns: Option<&str>, with_services: bool) -> ApiResult<Vec<IngressInfo>> {
    let items = ctx.list::<Ingress>(ns, &ListParams::default()).await?;
    let svcs = if with_services { Some(ctx.list::<Service>(ns, &ListParams::default()).await?) } else { None };
    let ctl = controllers(ctx).await?;
    Ok(items.iter().map(|i| ingress_dto(i, svcs.as_deref(), &ctl)).collect())
}

/// `GET /api/kubernetes/{id}/ingresses` (`withServices`).
pub async fn list_ingresses(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    Query(q): Q,
) -> ApiResult<Json<Vec<IngressInfo>>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    Ok(Json(ingresses(&ctx, None, flag(&q, "withServices")).await?))
}

/// `GET /api/kubernetes/{id}/ingresses/count`.
pub async fn count_ingresses(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<Json<usize>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    Ok(Json(ctx.list::<Ingress>(None, &ListParams::default()).await?.len()))
}

/// `GET /api/kubernetes/{id}/namespaces/{ns}/ingresses`.
pub async fn list_ns_ingresses(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns)): Path<(i64, String)>,
    Query(q): Q,
) -> ApiResult<Json<Vec<IngressInfo>>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    ctx.namespace(&ns)?;
    Ok(Json(ingresses(&ctx, Some(&ns), flag(&q, "withServices")).await?))
}

/// `GET /api/kubernetes/{id}/namespaces/{ns}/ingresses/{name}`.
pub async fn get_ingress(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns, name)): Path<(i64, String, String)>,
) -> ApiResult<Json<IngressInfo>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    ctx.namespace(&ns)?;
    object_name(&name)?;
    let i = ctx.api::<Ingress>(Some(&ns)).get(&name).await.map_err(kube_err)?;
    let svcs = ctx.list::<Service>(Some(&ns), &ListParams::default()).await?;
    Ok(Json(ingress_dto(&i, Some(&svcs), &controllers(&ctx).await?)))
}

/// `POST /api/kubernetes/{id}/namespaces/{ns}/ingresses`.
pub async fn create_ingress(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns)): Path<(i64, String)>,
    body: Bytes,
) -> ApiResult<StatusCode> {
    let ctx = Ctx::new(&state, &auth, id, Permission::Create).await?;
    ctx.namespace(&ns)?;
    let p: IngressWrite = parse_kube(&body)?;
    object_name(&p.name)?;
    super::ingress_ctl::check_class(&state, &ctx, &ns, &p.classname).await?;
    let ing = Ingress {
        metadata: ObjectMeta {
            name: Some(p.name.clone()),
            namespace: Some(ns.clone()),
            labels: Some(p.labels.clone()).filter(|m| !m.is_empty()),
            annotations: Some(p.annotations.clone()).filter(|m| !m.is_empty()),
            ..Default::default()
        },
        spec: Some(ingress_spec(&p)?),
        ..Default::default()
    };
    ctx.api::<Ingress>(Some(&ns)).create(&PostParams::default(), &ing).await.map_err(kube_err)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /api/kubernetes/{id}/namespaces/{ns}/ingresses` (name in the body): replaces
/// the spec, labels and annotations.
pub async fn update_ingress(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns)): Path<(i64, String)>,
    body: Bytes,
) -> ApiResult<StatusCode> {
    let ctx = Ctx::new(&state, &auth, id, Permission::Create).await?;
    ctx.namespace(&ns)?;
    let p: IngressWrite = parse_kube(&body)?;
    object_name(&p.name)?;
    super::ingress_ctl::check_class(&state, &ctx, &ns, &p.classname).await?;
    let api = ctx.api::<Ingress>(Some(&ns));
    let mut cur = api.get(&p.name).await.map_err(kube_err)?;
    cur.spec = Some(ingress_spec(&p)?);
    cur.metadata.labels = Some(p.labels.clone());
    cur.metadata.annotations = Some(p.annotations.clone());
    api.replace(&p.name, &PostParams::default(), &cur).await.map_err(kube_err)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/kubernetes/{id}/ingresses/delete` with `{"namespace": ["name"]}`.
pub async fn delete_ingresses(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<StatusCode> {
    let ctx = Ctx::new(&state, &auth, id, Permission::Delete).await?;
    let items = parse_namespaced(&ctx, &body)?;
    delete_namespaced::<Ingress>(&ctx, &items).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/kubernetes/{id}/ingressclasses` (readable by every user, as through the
/// proxy: needed to write ingresses).
pub async fn ingress_classes(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> ApiResult<Json<Vec<ClassDto>>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    let classes =
        Api::<IngressClass>::all(ctx.client.clone()).list(&ListParams::default()).await.map_err(kube_err)?.items;
    Ok(Json(
        classes
            .iter()
            .map(|c| {
                let ann = annotations(&c.metadata);
                ClassDto {
                    name: c.metadata.name.clone().unwrap_or_default(),
                    controller: c.spec.as_ref().and_then(|s| s.controller.clone()).unwrap_or_default(),
                    is_default: ann.get("ingressclass.kubernetes.io/is-default-class").is_some_and(|v| v == "true"),
                    annotations: ann,
                }
            })
            .collect(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crane_compat::kubernetes::{IngressPathWrite, IngressTlsWrite, ServicePortWrite};

    #[test]
    fn service_payload_to_spec_and_back() {
        let p = ServiceWrite {
            name: "web".into(),
            kind: "NodePort".into(),
            ports: vec![
                ServicePortWrite {
                    name: "http".into(),
                    port: 80,
                    targetport: "8080".into(),
                    nodeport: 30080,
                    ..Default::default()
                },
                ServicePortWrite {
                    port: 443,
                    targetport: "https".into(),
                    protocol: "udp".into(),
                    ..Default::default()
                },
                ServicePortWrite { port: 9000, targetport: Value::from(9001), ..Default::default() },
            ],
            selector: [("app".to_owned(), "web".to_owned())].into(),
            ..Default::default()
        };
        let spec = service_spec(&p).unwrap();
        let ports = spec.ports.clone().unwrap();
        assert_eq!(ports[0].target_port, Some(IntOrString::Int(8080)));
        assert_eq!(ports[0].node_port, Some(30080));
        assert_eq!(ports[1].target_port, Some(IntOrString::String("https".into())));
        assert_eq!(ports[1].protocol.as_deref(), Some("UDP"));
        assert_eq!(ports[2].target_port, Some(IntOrString::Int(9001)));
        let dto = service_dto(&Service { spec: Some(spec), ..Default::default() });
        assert_eq!((dto.kind.as_str(), dto.ports[1].target_port.as_str()), ("NodePort", "https"));
        assert!(service_spec(&ServiceWrite { kind: "Weird".into(), ..Default::default() }).is_err());
        let bad =
            ServiceWrite { ports: vec![ServicePortWrite { port: 0, ..Default::default() }], ..Default::default() };
        assert!(service_spec(&bad).is_err());
    }

    #[test]
    fn ingress_payload_to_spec_and_back() {
        let p = IngressWrite {
            name: "web".into(),
            classname: "nginx".into(),
            hosts: vec!["a.example".into(), "empty.example".into()],
            paths: vec![
                IngressPathWrite {
                    host: "a.example".into(),
                    path: "/".into(),
                    servicename: "web".into(),
                    port: 80,
                    ..Default::default()
                },
                IngressPathWrite {
                    host: "a.example".into(),
                    path: "/api".into(),
                    pathtype: "Exact".into(),
                    servicename: "api".into(),
                    portname: "http".into(),
                    ..Default::default()
                },
            ],
            tls: vec![IngressTlsWrite { hosts: vec!["a.example".into()], secretname: "tls".into() }],
            ..Default::default()
        };
        let spec = ingress_spec(&p).unwrap();
        let rules = spec.rules.clone().unwrap();
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0].http.as_ref().unwrap().paths.len(), 2);
        assert!(rules[1].http.is_none());
        let ing = Ingress {
            metadata: ObjectMeta { name: Some("web".into()), namespace: Some("apps".into()), ..Default::default() },
            spec: Some(spec),
            ..Default::default()
        };
        let ctl: BTreeMap<String, String> = [("nginx".to_owned(), "k8s.io/ingress-nginx".to_owned())].into();
        let svc = Service {
            metadata: ObjectMeta { name: Some("web".into()), namespace: Some("apps".into()), ..Default::default() },
            ..Default::default()
        };
        let dto = ingress_dto(&ing, Some(&[svc]), &ctl);
        assert_eq!(dto.kind, "k8s.io/ingress-nginx");
        assert_eq!(dto.hosts, ["a.example", "empty.example"]);
        assert_eq!((dto.paths[0].port, dto.paths[0].has_service), (80, true));
        assert_eq!((dto.paths[1].port_name.as_str(), dto.paths[1].has_service), ("http", false));
        assert_eq!(dto.tls[0].secret_name, "tls");
        let no_port = IngressWrite {
            paths: vec![IngressPathWrite { servicename: "x".into(), ..Default::default() }],
            ..Default::default()
        };
        assert!(ingress_spec(&no_port).is_err());
    }
}
