//! `GET /api/kubernetes/{id}/describe`: a `kubectl describe`-like text for the common
//! kinds, built from the object and its events (no kubectl involved). Secret values
//! are never shown, only their sizes.

use std::collections::BTreeMap;
use std::fmt::{Debug, Write};

use axum::Json;
use axum::extract::{Path, Query, State};
use crane_core::rbac::Permission;
use k8s_openapi::NamespaceResourceScope;
use k8s_openapi::api::apps::v1::{DaemonSet, Deployment, StatefulSet};
use k8s_openapi::api::batch::v1::{CronJob, Job};
use k8s_openapi::api::core::v1::{
    ConfigMap, Event, Namespace, Node, PersistentVolume, PersistentVolumeClaim, Pod, Secret, Service,
};
use k8s_openapi::api::networking::v1::Ingress;
use kube::Api;
use kube::api::ListParams;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::{Ctx, kube_err, loose_name, object_name};
use crate::api::auth::Auth;
use crate::api::error::{ApiError, ApiResult};
use crate::state::AppState;

/// Canonical kind for a (case-insensitive) kind name, plural or short name.
pub fn canonical_kind(kind: &str) -> Option<&'static str> {
    Some(match kind.to_ascii_lowercase().as_str() {
        "pod" | "pods" | "po" => "Pod",
        "deployment" | "deployments" | "deploy" => "Deployment",
        "statefulset" | "statefulsets" | "sts" => "StatefulSet",
        "daemonset" | "daemonsets" | "ds" => "DaemonSet",
        "service" | "services" | "svc" => "Service",
        "ingress" | "ingresses" | "ing" => "Ingress",
        "configmap" | "configmaps" | "cm" => "ConfigMap",
        "secret" | "secrets" => "Secret",
        "persistentvolumeclaim" | "persistentvolumeclaims" | "pvc" => "PersistentVolumeClaim",
        "persistentvolume" | "persistentvolumes" | "pv" => "PersistentVolume",
        "node" | "nodes" | "no" => "Node",
        "namespace" | "namespaces" | "ns" => "Namespace",
        "job" | "jobs" => "Job",
        "cronjob" | "cronjobs" | "cj" => "CronJob",
        _ => return None,
    })
}

async fn get_ns<K>(ctx: &Ctx, ns: &str, name: &str) -> ApiResult<Value>
where
    K: kube::Resource<Scope = NamespaceResourceScope, DynamicType = ()> + Clone + DeserializeOwned + Debug + Serialize,
{
    let o = ctx.api::<K>(Some(ns)).get(name).await.map_err(kube_err)?;
    serde_json::to_value(o).map_err(ApiError::internal)
}

async fn get_cluster<K>(ctx: &Ctx, name: &str) -> ApiResult<Value>
where
    K: kube::Resource<Scope = k8s_openapi::ClusterResourceScope, DynamicType = ()>
        + Clone
        + DeserializeOwned
        + Debug
        + Serialize,
{
    let o = Api::<K>::all(ctx.client.clone()).get(name).await.map_err(kube_err)?;
    serde_json::to_value(o).map_err(ApiError::internal)
}

/// `GET /api/kubernetes/{id}/describe?name=&kind=&namespace=` → `{"describe": "..."}`.
pub async fn describe(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    Query(q): Query<BTreeMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let ctx = Ctx::new(&state, &auth, id, Permission::ResourceRead).await?;
    let name = q.get("name").map(String::as_str).unwrap_or_default();
    let kind = q
        .get("kind")
        .and_then(|k| canonical_kind(k))
        .ok_or_else(|| ApiError::bad_request("kind is missing or not supported"))?;
    let ns = q.get("namespace").map(String::as_str).filter(|n| !n.is_empty());
    let namespaced = !matches!(kind, "Node" | "Namespace" | "PersistentVolume");
    let ns = if namespaced {
        let ns = ns.unwrap_or("default");
        ctx.namespace(ns)?;
        Some(ns)
    } else {
        None
    };
    if kind == "Node" {
        loose_name(name)?;
    } else {
        object_name(name)?;
    }
    let obj = match (kind, ns) {
        ("Pod", Some(n)) => get_ns::<Pod>(&ctx, n, name).await?,
        ("Deployment", Some(n)) => get_ns::<Deployment>(&ctx, n, name).await?,
        ("StatefulSet", Some(n)) => get_ns::<StatefulSet>(&ctx, n, name).await?,
        ("DaemonSet", Some(n)) => get_ns::<DaemonSet>(&ctx, n, name).await?,
        ("Service", Some(n)) => get_ns::<Service>(&ctx, n, name).await?,
        ("Ingress", Some(n)) => get_ns::<Ingress>(&ctx, n, name).await?,
        ("ConfigMap", Some(n)) => get_ns::<ConfigMap>(&ctx, n, name).await?,
        ("Secret", Some(n)) => get_ns::<Secret>(&ctx, n, name).await?,
        ("PersistentVolumeClaim", Some(n)) => get_ns::<PersistentVolumeClaim>(&ctx, n, name).await?,
        ("Job", Some(n)) => get_ns::<Job>(&ctx, n, name).await?,
        ("CronJob", Some(n)) => get_ns::<CronJob>(&ctx, n, name).await?,
        ("Node", _) => get_cluster::<Node>(&ctx, name).await?,
        ("Namespace", _) => {
            ctx.namespace(name)?;
            get_cluster::<Namespace>(&ctx, name).await?
        }
        ("PersistentVolume", _) => {
            ctx.cluster()?;
            get_cluster::<PersistentVolume>(&ctx, name).await?
        }
        _ => return Err(ApiError::bad_request("kind is missing or not supported")),
    };
    let lp = ListParams::default().fields(&format!("involvedObject.name={name},involvedObject.kind={kind}"));
    let event_ns = if kind == "Namespace" { Some(name) } else { ns };
    let mut events: Vec<Value> = ctx
        .list::<Event>(event_ns, &lp)
        .await
        .unwrap_or_default()
        .into_iter()
        .filter_map(|e| serde_json::to_value(e).ok())
        .collect();
    events.sort_by_key(last_seen);
    Ok(Json(json!({"describe": render(kind, &obj, &events)})))
}

// --- rendering ------------------------------------------------------------------------------

/// Text of a scalar JSON value (`<none>` when missing).
fn text(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => "<none>".into(),
        Some(Value::String(s)) if s.is_empty() => "<none>".into(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(a)) if a.is_empty() => "<none>".into(),
        Some(Value::Array(a)) => a.iter().map(|x| text(Some(x))).collect::<Vec<_>>().join(", "),
        Some(Value::Object(o)) if o.is_empty() => "<none>".into(),
        Some(Value::Object(o)) => {
            o.iter().map(|(k, v)| format!("{k}={}", text(Some(v)))).collect::<Vec<_>>().join(", ")
        }
        Some(v) => v.to_string(),
    }
}

fn at(v: &Value, ptr: &str) -> String {
    text(v.pointer(ptr))
}

/// Column where values start.
const VALUE_COL: usize = 22;

fn value_col(indent: usize, key: &str) -> usize {
    VALUE_COL.max(indent + key.len() + 2)
}

fn line(out: &mut String, indent: usize, key: &str, val: &str) {
    let label = format!("{}{key}:", " ".repeat(indent));
    let w = value_col(indent, key);
    let _ = writeln!(out, "{}", format!("{label:<w$}{val}").trim_end());
}

/// A `key=value` map, one per line, aligned under the first one.
fn map_block(out: &mut String, indent: usize, key: &str, m: Option<&Value>) {
    let entries: Vec<String> = m
        .and_then(Value::as_object)
        .map(|o| {
            o.iter()
                .map(|(k, v)| format!("{k}={}", v.as_str().map(str::to_owned).unwrap_or_else(|| v.to_string())))
                .collect()
        })
        .unwrap_or_default();
    if entries.is_empty() {
        line(out, indent, key, "<none>");
        return;
    }
    line(out, indent, key, &entries[0]);
    for e in &entries[1..] {
        let _ = writeln!(out, "{}{e}", " ".repeat(value_col(indent, key)));
    }
}

fn metadata(out: &mut String, obj: &Value, namespaced: bool) {
    line(out, 0, "Name", &at(obj, "/metadata/name"));
    if namespaced {
        line(out, 0, "Namespace", &at(obj, "/metadata/namespace"));
    }
    map_block(out, 0, "Labels", obj.pointer("/metadata/labels"));
    let mut ann = obj.pointer("/metadata/annotations").cloned().unwrap_or(Value::Null);
    if let Some(a) = ann.as_object_mut() {
        a.remove("kubectl.kubernetes.io/last-applied-configuration");
    }
    map_block(out, 0, "Annotations", Some(&ann));
    line(out, 0, "CreationTimestamp", &at(obj, "/metadata/creationTimestamp"));
    if let Some(o) = obj.pointer("/metadata/ownerReferences/0") {
        line(out, 0, "Controlled By", &format!("{}/{}", at(o, "/kind"), at(o, "/name")));
    }
}

fn containers(out: &mut String, indent: usize, title: &str, list: Option<&Value>, statuses: Option<&Value>) {
    let Some(list) = list.and_then(Value::as_array).filter(|l| !l.is_empty()) else { return };
    let _ = writeln!(out, "{}{title}:", " ".repeat(indent));
    for c in list {
        let name = at(c, "/name");
        let _ = writeln!(out, "{}{name}:", " ".repeat(indent + 2));
        let i = indent + 4;
        line(out, i, "Image", &at(c, "/image"));
        let ports: Vec<String> = c
            .get("ports")
            .and_then(Value::as_array)
            .map(|p| {
                p.iter()
                    .map(|p| {
                        format!(
                            "{}/{}",
                            at(p, "/containerPort"),
                            p.get("protocol").and_then(Value::as_str).unwrap_or("TCP")
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        line(out, i, "Ports", &if ports.is_empty() { "<none>".into() } else { ports.join(", ") });
        if c.get("command").is_some() {
            line(out, i, "Command", &at(c, "/command"));
        }
        if c.get("args").is_some() {
            line(out, i, "Args", &at(c, "/args"));
        }
        if let Some(s) =
            statuses.and_then(Value::as_array).and_then(|s| s.iter().find(|s| s.get("name") == c.get("name")))
        {
            let state = s.get("state").and_then(Value::as_object).and_then(|o| o.iter().next());
            if let Some((k, v)) = state {
                let mut st = capitalize(k);
                if let Some(r) = v.get("reason").and_then(Value::as_str) {
                    st.push_str(&format!(" ({r})"));
                }
                line(out, i, "State", &st);
                if let Some(t) = v.get("startedAt").and_then(Value::as_str) {
                    line(out, i + 2, "Started", t);
                }
            }
            line(out, i, "Ready", &at(s, "/ready"));
            line(out, i, "Restart Count", &at(s, "/restartCount"));
        }
        if let Some(l) = c.pointer("/resources/limits") {
            map_block(out, i, "Limits", Some(l));
        }
        if let Some(r) = c.pointer("/resources/requests") {
            map_block(out, i, "Requests", Some(r));
        }
        let env: Vec<String> = c
            .get("env")
            .and_then(Value::as_array)
            .map(|e| {
                e.iter()
                    .map(|e| match e.get("value") {
                        Some(v) => format!("{}={}", at(e, "/name"), text(Some(v))),
                        None => format!("{}=<set from a reference>", at(e, "/name")),
                    })
                    .collect()
            })
            .unwrap_or_default();
        if !env.is_empty() {
            let _ = writeln!(out, "{}Environment:", " ".repeat(i));
            for e in env {
                let _ = writeln!(out, "{}{e}", " ".repeat(i + 2));
            }
        }
        if let Some(m) = c.get("volumeMounts").and_then(Value::as_array).filter(|m| !m.is_empty()) {
            let _ = writeln!(out, "{}Mounts:", " ".repeat(i));
            for m in m {
                let ro = if m.get("readOnly").and_then(Value::as_bool).unwrap_or(false) { "ro" } else { "rw" };
                let _ = writeln!(out, "{}{} from {} ({ro})", " ".repeat(i + 2), at(m, "/mountPath"), at(m, "/name"));
            }
        }
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

fn volumes(out: &mut String, indent: usize, spec: &Value) {
    let Some(v) = spec.get("volumes").and_then(Value::as_array).filter(|v| !v.is_empty()) else { return };
    let _ = writeln!(out, "{}Volumes:", " ".repeat(indent));
    for vol in v {
        let source = vol.as_object().and_then(|o| o.iter().find(|(k, _)| k.as_str() != "name"));
        let desc = match source {
            Some((k, s)) => {
                let target = s
                    .get("claimName")
                    .or_else(|| s.get("name"))
                    .or_else(|| s.get("secretName"))
                    .or_else(|| s.get("path"))
                    .and_then(Value::as_str);
                match target {
                    Some(t) => format!("{k} ({t})"),
                    None => k.clone(),
                }
            }
            None => "<unknown>".into(),
        };
        let _ = writeln!(out, "{}{}: {desc}", " ".repeat(indent + 2), at(vol, "/name"));
    }
}

fn pod_template(out: &mut String, obj: &Value, ptr: &str) {
    let Some(t) = obj.pointer(ptr) else { return };
    let _ = writeln!(out, "Pod Template:");
    map_block(out, 2, "Labels", t.pointer("/metadata/labels"));
    if let Some(sa) = t.pointer("/spec/serviceAccountName").and_then(Value::as_str) {
        line(out, 2, "Service Account", sa);
    }
    let spec = t.get("spec").cloned().unwrap_or(Value::Null);
    containers(out, 2, "Init Containers", spec.get("initContainers"), None);
    containers(out, 2, "Containers", spec.get("containers"), None);
    volumes(out, 2, &spec);
}

fn conditions(out: &mut String, obj: &Value) {
    let Some(c) = obj.pointer("/status/conditions").and_then(Value::as_array).filter(|c| !c.is_empty()) else {
        return;
    };
    let _ = writeln!(out, "Conditions:");
    let _ = writeln!(out, "  {:<28}{:<8}Reason", "Type", "Status");
    for c in c {
        let reason = c.get("reason").and_then(Value::as_str).unwrap_or("");
        let _ = writeln!(out, "{}", format!("  {:<28}{:<8}{reason}", at(c, "/type"), at(c, "/status")).trim_end());
    }
}

fn last_seen(e: &Value) -> String {
    ["/lastTimestamp", "/eventTime", "/firstTimestamp", "/metadata/creationTimestamp"]
        .iter()
        .find_map(|p| e.pointer(p).and_then(Value::as_str).map(str::to_owned))
        .unwrap_or_default()
}

fn events(out: &mut String, events: &[Value]) {
    if events.is_empty() {
        let _ = writeln!(out, "Events:                <none>");
        return;
    }
    let _ = writeln!(out, "Events:");
    let _ = writeln!(out, "  {:<9}{:<24}{:<22}{:<7}{:<28}Message", "Type", "Reason", "Last Seen", "Count", "From");
    for e in events {
        let from = e
            .pointer("/source/component")
            .or_else(|| e.get("reportingComponent"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let count = e.get("count").and_then(Value::as_i64).unwrap_or(1);
        let msg = e.get("message").and_then(Value::as_str).unwrap_or("").trim();
        let _ = writeln!(
            out,
            "  {:<9}{:<24}{:<22}{:<7}{:<28}{msg}",
            at(e, "/type"),
            at(e, "/reason"),
            last_seen(e),
            count,
            from
        );
    }
}

/// Decoded size of a base64 value.
fn b64_len(s: &str) -> usize {
    let s = s.trim_end_matches('=');
    s.len() * 3 / 4
}

/// The describe text of `obj` (a `kind` object as JSON) with its events.
pub fn render(kind: &str, obj: &Value, evs: &[Value]) -> String {
    let mut out = String::new();
    let o = &mut out;
    let namespaced = !matches!(kind, "Node" | "Namespace" | "PersistentVolume");
    metadata(o, obj, namespaced);
    match kind {
        "Pod" => {
            line(o, 0, "Node", &at(obj, "/spec/nodeName"));
            line(o, 0, "Start Time", &at(obj, "/status/startTime"));
            line(o, 0, "Status", &at(obj, "/status/phase"));
            if let Some(r) = obj.pointer("/status/reason") {
                line(o, 0, "Reason", &text(Some(r)));
            }
            line(o, 0, "IP", &at(obj, "/status/podIP"));
            line(o, 0, "QoS Class", &at(obj, "/status/qosClass"));
            line(o, 0, "Service Account", &at(obj, "/spec/serviceAccountName"));
            let spec = obj.get("spec").cloned().unwrap_or(Value::Null);
            containers(
                o,
                0,
                "Init Containers",
                spec.get("initContainers"),
                obj.pointer("/status/initContainerStatuses"),
            );
            containers(o, 0, "Containers", spec.get("containers"), obj.pointer("/status/containerStatuses"));
            conditions(o, obj);
            volumes(o, 0, &spec);
            map_block(o, 0, "Node-Selectors", spec.get("nodeSelector"));
            let tol: Vec<String> = spec
                .get("tolerations")
                .and_then(Value::as_array)
                .map(|t| {
                    t.iter()
                        .map(|t| {
                            let mut s = t.get("key").and_then(Value::as_str).unwrap_or("").to_owned();
                            if let Some(v) = t.get("value").and_then(Value::as_str) {
                                s.push_str(&format!("={v}"));
                            }
                            if let Some(e) = t.get("effect").and_then(Value::as_str) {
                                s.push_str(&format!(":{e}"));
                            }
                            s
                        })
                        .collect()
                })
                .unwrap_or_default();
            line(o, 0, "Tolerations", &if tol.is_empty() { "<none>".into() } else { tol.join(", ") });
        }
        "Deployment" => {
            line(o, 0, "Selector", &at(obj, "/spec/selector/matchLabels"));
            let n = |p: &str| obj.pointer(p).and_then(Value::as_i64).unwrap_or(0);
            let total = n("/status/replicas");
            line(
                o,
                0,
                "Replicas",
                &format!(
                    "{} desired | {} updated | {total} total | {} available | {} unavailable",
                    n("/spec/replicas"),
                    n("/status/updatedReplicas"),
                    n("/status/availableReplicas"),
                    n("/status/unavailableReplicas")
                ),
            );
            line(o, 0, "StrategyType", &at(obj, "/spec/strategy/type"));
            line(
                o,
                0,
                "MinReadySeconds",
                &obj.pointer("/spec/minReadySeconds").and_then(Value::as_i64).unwrap_or(0).to_string(),
            );
            pod_template(o, obj, "/spec/template");
            conditions(o, obj);
        }
        "StatefulSet" => {
            line(o, 0, "Selector", &at(obj, "/spec/selector/matchLabels"));
            line(o, 0, "Service Name", &at(obj, "/spec/serviceName"));
            let n = |p: &str| obj.pointer(p).and_then(Value::as_i64).unwrap_or(0);
            line(
                o,
                0,
                "Replicas",
                &format!(
                    "{} desired | {} total | {} ready",
                    n("/spec/replicas"),
                    n("/status/replicas"),
                    n("/status/readyReplicas")
                ),
            );
            line(o, 0, "Update Strategy", &at(obj, "/spec/updateStrategy/type"));
            pod_template(o, obj, "/spec/template");
            if let Some(v) = obj.pointer("/spec/volumeClaimTemplates").and_then(Value::as_array) {
                let names: Vec<String> = v.iter().map(|c| at(c, "/metadata/name")).collect();
                line(o, 0, "Volume Claims", &names.join(", "));
            }
            conditions(o, obj);
        }
        "DaemonSet" => {
            line(o, 0, "Selector", &at(obj, "/spec/selector/matchLabels"));
            let n = |p: &str| obj.pointer(p).and_then(Value::as_i64).unwrap_or(0);
            line(o, 0, "Desired Number of Nodes Scheduled", &n("/status/desiredNumberScheduled").to_string());
            line(o, 0, "Current Number of Nodes Scheduled", &n("/status/currentNumberScheduled").to_string());
            line(
                o,
                0,
                "Number of Nodes Scheduled with Up-to-date Pods",
                &n("/status/updatedNumberScheduled").to_string(),
            );
            line(o, 0, "Number of Nodes Scheduled with Available Pods", &n("/status/numberAvailable").to_string());
            line(o, 0, "Number of Nodes Misscheduled", &n("/status/numberMisscheduled").to_string());
            line(o, 0, "Pods Status", &format!("{} Ready", n("/status/numberReady")));
            pod_template(o, obj, "/spec/template");
            conditions(o, obj);
        }
        "Service" => {
            map_block(o, 0, "Selector", obj.pointer("/spec/selector"));
            line(o, 0, "Type", &at(obj, "/spec/type"));
            line(o, 0, "IP Families", &at(obj, "/spec/ipFamilies"));
            line(o, 0, "IPs", &at(obj, "/spec/clusterIPs"));
            if obj.pointer("/spec/externalIPs").is_some() {
                line(o, 0, "External IPs", &at(obj, "/spec/externalIPs"));
            }
            if obj.pointer("/spec/externalName").is_some() {
                line(o, 0, "External Name", &at(obj, "/spec/externalName"));
            }
            if let Some(i) = obj.pointer("/status/loadBalancer/ingress").and_then(Value::as_array) {
                let lb: Vec<String> = i
                    .iter()
                    .filter_map(|x| {
                        x.get("ip").or_else(|| x.get("hostname")).and_then(Value::as_str).map(str::to_owned)
                    })
                    .collect();
                line(o, 0, "LoadBalancer Ingress", &lb.join(", "));
            }
            for p in obj.pointer("/spec/ports").and_then(Value::as_array).into_iter().flatten() {
                let name = p.get("name").and_then(Value::as_str).unwrap_or("<unset>");
                let proto = p.get("protocol").and_then(Value::as_str).unwrap_or("TCP");
                line(o, 0, "Port", &format!("{name}  {}/{proto}", at(p, "/port")));
                line(o, 0, "TargetPort", &format!("{}/{proto}", at(p, "/targetPort")));
                if let Some(np) = p.get("nodePort") {
                    line(o, 0, "NodePort", &format!("{name}  {}/{proto}", text(Some(np))));
                }
            }
            line(o, 0, "Session Affinity", &at(obj, "/spec/sessionAffinity"));
        }
        "Ingress" => {
            line(o, 0, "Ingress Class", &at(obj, "/spec/ingressClassName"));
            if let Some(b) = obj.pointer("/spec/defaultBackend") {
                line(o, 0, "Default backend", &backend(b));
            }
            if let Some(tls) = obj.pointer("/spec/tls").and_then(Value::as_array) {
                let _ = writeln!(o, "TLS:");
                for t in tls {
                    let _ = writeln!(o, "  {} terminates {}", at(t, "/secretName"), at(t, "/hosts"));
                }
            }
            let _ = writeln!(o, "Rules:");
            let _ = writeln!(o, "  {:<24}{:<24}Backends", "Host", "Path");
            for r in obj.pointer("/spec/rules").and_then(Value::as_array).into_iter().flatten() {
                let host = r.get("host").and_then(Value::as_str).unwrap_or("*");
                let paths = r.pointer("/http/paths").and_then(Value::as_array).cloned().unwrap_or_default();
                if paths.is_empty() {
                    let _ = writeln!(o, "  {host}");
                }
                for p in paths {
                    let path = p.get("path").and_then(Value::as_str).unwrap_or("/");
                    let b = p.get("backend").map(backend).unwrap_or_default();
                    let _ = writeln!(o, "  {host:<24}{path:<24}{b}");
                }
            }
            let lb: Vec<String> = obj
                .pointer("/status/loadBalancer/ingress")
                .and_then(Value::as_array)
                .map(|i| {
                    i.iter()
                        .filter_map(|x| {
                            x.get("ip").or_else(|| x.get("hostname")).and_then(Value::as_str).map(str::to_owned)
                        })
                        .collect()
                })
                .unwrap_or_default();
            line(o, 0, "Address", &lb.join(", "));
        }
        "ConfigMap" => {
            let _ = writeln!(o, "\nData\n====");
            for (k, v) in obj.get("data").and_then(Value::as_object).into_iter().flatten() {
                let _ = writeln!(o, "{k}:\n----\n{}\n", v.as_str().unwrap_or_default());
            }
            let _ = writeln!(o, "\nBinaryData\n====");
            for (k, v) in obj.get("binaryData").and_then(Value::as_object).into_iter().flatten() {
                let _ = writeln!(o, "{k}: {} bytes", b64_len(v.as_str().unwrap_or_default()));
            }
        }
        "Secret" => {
            line(o, 0, "Type", &at(obj, "/type"));
            let _ = writeln!(o, "\nData\n====");
            for (k, v) in obj.get("data").and_then(Value::as_object).into_iter().flatten() {
                let _ = writeln!(o, "{k}:  {} bytes", b64_len(v.as_str().unwrap_or_default()));
            }
        }
        "PersistentVolumeClaim" => {
            line(o, 0, "StorageClass", &at(obj, "/spec/storageClassName"));
            line(o, 0, "Status", &at(obj, "/status/phase"));
            line(o, 0, "Volume", &at(obj, "/spec/volumeName"));
            line(o, 0, "Requested", &at(obj, "/spec/resources/requests/storage"));
            line(o, 0, "Capacity", &at(obj, "/status/capacity/storage"));
            line(o, 0, "Access Modes", &at(obj, "/spec/accessModes"));
            line(o, 0, "VolumeMode", &at(obj, "/spec/volumeMode"));
            conditions(o, obj);
        }
        "PersistentVolume" => {
            line(o, 0, "StorageClass", &at(obj, "/spec/storageClassName"));
            line(o, 0, "Status", &at(obj, "/status/phase"));
            let claim = obj.pointer("/spec/claimRef").map(|c| format!("{}/{}", at(c, "/namespace"), at(c, "/name")));
            line(o, 0, "Claim", &claim.unwrap_or_else(|| "<none>".into()));
            line(o, 0, "Reclaim Policy", &at(obj, "/spec/persistentVolumeReclaimPolicy"));
            line(o, 0, "Access Modes", &at(obj, "/spec/accessModes"));
            line(o, 0, "VolumeMode", &at(obj, "/spec/volumeMode"));
            line(o, 0, "Capacity", &at(obj, "/spec/capacity/storage"));
        }
        "Node" => {
            let roles: Vec<&str> = obj
                .pointer("/metadata/labels")
                .and_then(Value::as_object)
                .map(|l| l.keys().filter_map(|k| k.strip_prefix("node-role.kubernetes.io/")).collect())
                .unwrap_or_default();
            line(o, 0, "Roles", &if roles.is_empty() { "<none>".into() } else { roles.join(",") });
            let taints: Vec<String> = obj
                .pointer("/spec/taints")
                .and_then(Value::as_array)
                .map(|t| t.iter().map(|t| format!("{}:{}", at(t, "/key"), at(t, "/effect"))).collect())
                .unwrap_or_default();
            line(o, 0, "Taints", &if taints.is_empty() { "<none>".into() } else { taints.join(", ") });
            line(
                o,
                0,
                "Unschedulable",
                &obj.pointer("/spec/unschedulable").and_then(Value::as_bool).unwrap_or(false).to_string(),
            );
            conditions(o, obj);
            let _ = writeln!(o, "Addresses:");
            for a in obj.pointer("/status/addresses").and_then(Value::as_array).into_iter().flatten() {
                let _ = writeln!(o, "  {}: {}", at(a, "/type"), at(a, "/address"));
            }
            map_block(o, 0, "Capacity", obj.pointer("/status/capacity"));
            map_block(o, 0, "Allocatable", obj.pointer("/status/allocatable"));
            let _ = writeln!(o, "System Info:");
            for (k, p) in [
                ("Kernel Version", "kernelVersion"),
                ("OS Image", "osImage"),
                ("Operating System", "operatingSystem"),
                ("Architecture", "architecture"),
                ("Container Runtime Version", "containerRuntimeVersion"),
                ("Kubelet Version", "kubeletVersion"),
            ] {
                line(o, 2, k, &at(obj, &format!("/status/nodeInfo/{p}")));
            }
            line(o, 0, "PodCIDR", &at(obj, "/spec/podCIDR"));
        }
        "Namespace" => {
            line(o, 0, "Status", &at(obj, "/status/phase"));
        }
        "Job" => {
            line(o, 0, "Parallelism", &at(obj, "/spec/parallelism"));
            line(o, 0, "Completions", &at(obj, "/spec/completions"));
            line(o, 0, "Backoff Limit", &at(obj, "/spec/backoffLimit"));
            line(o, 0, "Start Time", &at(obj, "/status/startTime"));
            line(o, 0, "Completed At", &at(obj, "/status/completionTime"));
            let n = |p: &str| obj.pointer(p).and_then(Value::as_i64).unwrap_or(0);
            line(
                o,
                0,
                "Pods Statuses",
                &format!(
                    "{} Active / {} Succeeded / {} Failed",
                    n("/status/active"),
                    n("/status/succeeded"),
                    n("/status/failed")
                ),
            );
            pod_template(o, obj, "/spec/template");
            conditions(o, obj);
        }
        "CronJob" => {
            line(o, 0, "Schedule", &at(obj, "/spec/schedule"));
            line(o, 0, "Concurrency Policy", &at(obj, "/spec/concurrencyPolicy"));
            line(o, 0, "Suspend", &obj.pointer("/spec/suspend").and_then(Value::as_bool).unwrap_or(false).to_string());
            line(o, 0, "Last Schedule Time", &at(obj, "/status/lastScheduleTime"));
            let active: Vec<String> = obj
                .pointer("/status/active")
                .and_then(Value::as_array)
                .map(|a| a.iter().map(|j| at(j, "/name")).collect())
                .unwrap_or_default();
            line(o, 0, "Active Jobs", &if active.is_empty() { "<none>".into() } else { active.join(", ") });
            pod_template(o, obj, "/spec/jobTemplate/spec/template");
        }
        _ => {}
    }
    events(o, evs);
    out
}

fn backend(b: &Value) -> String {
    match b.get("service") {
        Some(s) => {
            let port = s.pointer("/port/number").or_else(|| s.pointer("/port/name"));
            format!("{}:{}", at(s, "/name"), text(port))
        }
        None => b.get("resource").map(|r| format!("{}/{}", at(r, "/kind"), at(r, "/name"))).unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds() {
        assert_eq!(canonical_kind("pod"), Some("Pod"));
        assert_eq!(canonical_kind("Deployments"), Some("Deployment"));
        assert_eq!(canonical_kind("pvc"), Some("PersistentVolumeClaim"));
        assert_eq!(canonical_kind("CustomThing"), None);
    }

    #[test]
    fn renders_a_pod_with_events() {
        let pod = json!({
            "metadata": {"name": "web-1", "namespace": "a", "labels": {"app": "web", "tier": "fe"},
                "creationTimestamp": "2026-01-01T00:00:00Z",
                "ownerReferences": [{"kind": "ReplicaSet", "name": "web-abc"}]},
            "spec": {"nodeName": "n1", "containers": [{"name": "web", "image": "nginx:1",
                "ports": [{"containerPort": 80}], "env": [{"name": "A", "value": "1"},
                {"name": "B", "valueFrom": {"secretKeyRef": {"name": "s", "key": "k"}}}],
                "resources": {"limits": {"cpu": "100m"}}}],
                "volumes": [{"name": "data", "persistentVolumeClaim": {"claimName": "data"}}]},
            "status": {"phase": "Running", "podIP": "10.0.0.1",
                "conditions": [{"type": "Ready", "status": "True"}],
                "containerStatuses": [{"name": "web", "ready": true, "restartCount": 2,
                    "state": {"running": {"startedAt": "2026-01-01T00:00:05Z"}}}]}
        });
        let ev = vec![json!({"type": "Normal", "reason": "Pulled", "message": "pulled image",
            "lastTimestamp": "2026-01-01T00:00:04Z", "count": 1, "source": {"component": "kubelet"}})];
        let t = render("Pod", &pod, &ev);
        for want in [
            "Name:                 web-1",
            "Namespace:            a",
            "Labels:               app=web\n                      tier=fe",
            "Controlled By:        ReplicaSet/web-abc",
            "Node:                 n1",
            "Status:               Running",
            "    Image:            nginx:1",
            "    Ports:            80/TCP",
            "    State:            Running",
            "    Restart Count:    2",
            "A=1",
            "B=<set from a reference>",
            "data: persistentVolumeClaim (data)",
            "Ready                       True",
            "Pulled",
            "kubelet",
        ] {
            assert!(t.contains(want), "missing {want:?} in\n{t}");
        }
    }

    #[test]
    fn secrets_show_sizes_only() {
        let s = json!({"metadata": {"name": "creds", "namespace": "a"}, "type": "Opaque",
            "data": {"token": "dDBw", "pw": "c2VjcmV0MQ=="}});
        let t = render("Secret", &s, &[]);
        assert!(t.contains("token:  3 bytes") && t.contains("pw:  7 bytes"), "{t}");
        assert!(!t.contains("dDBw") && !t.contains("c2VjcmV0MQ"), "{t}");
        assert!(t.contains("Events:                <none>"));
    }

    #[test]
    fn renders_workloads_and_network() {
        let d = json!({"metadata": {"name": "web", "namespace": "a"},
            "spec": {"replicas": 2, "selector": {"matchLabels": {"app": "web"}}, "strategy": {"type": "RollingUpdate"},
                "template": {"metadata": {"labels": {"app": "web"}}, "spec": {"containers": [{"name": "c", "image": "busybox"}]}}},
            "status": {"replicas": 2, "updatedReplicas": 2, "availableReplicas": 1, "unavailableReplicas": 1}});
        let t = render("Deployment", &d, &[]);
        assert!(t.contains("2 desired | 2 updated | 2 total | 1 available | 1 unavailable"), "{t}");
        assert!(t.contains("Pod Template:") && t.contains("      Image:          busybox"), "{t}");
        let i = json!({"metadata": {"name": "web", "namespace": "a"}, "spec": {"ingressClassName": "traefik",
            "rules": [{"host": "x.example", "http": {"paths": [{"path": "/", "backend": {"service": {"name": "web", "port": {"number": 80}}}}]}}]}});
        let t = render("Ingress", &i, &[]);
        assert!(t.contains("Ingress Class:        traefik") && t.contains("web:80"), "{t}");
        let n = json!({"metadata": {"name": "n1", "labels": {"node-role.kubernetes.io/control-plane": "true"}},
            "status": {"nodeInfo": {"kubeletVersion": "v1.33"}}});
        let t = render("Node", &n, &[]);
        assert!(
            t.contains("Roles:                control-plane") && t.contains("v1.33") && !t.contains("Namespace:"),
            "{t}"
        );
    }
}
