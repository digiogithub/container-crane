//! Node maintenance: cordon/uncordon and drain (cordon, then evict every pod that is
//! not managed by a DaemonSet and is not a static/mirror pod).

use std::time::{Duration, Instant};

use k8s_openapi::api::core::v1::{Node, Pod};
use kube::api::{Api, DeleteParams, EvictParams, ListParams, Patch, PatchParams};
use serde::Serialize;

#[derive(Debug, thiserror::Error)]
pub enum NodeError {
    #[error("{0}")]
    Kube(String),
    /// The options forbid removing these pods (`namespace/name: reason`); nothing was
    /// changed, the node is not cordoned.
    #[error("cannot drain: {}", .0.join("; "))]
    Blocked(Vec<String>),
}

/// How to drain, with `kubectl drain` meanings. [`Default`] is the lenient drain:
/// DaemonSet pods are skipped, pods with emptyDir data and pods without a controller
/// are evicted too, through the eviction API, one attempt each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrainOptions {
    /// Skip DaemonSet pods; when false, their presence blocks the drain.
    pub ignore_daemonsets: bool,
    /// Remove pods with emptyDir volumes (their data is lost); when false they block.
    pub delete_emptydir_data: bool,
    /// Remove pods that no controller will recreate; when false they block.
    pub force: bool,
    /// Delete pods instead of evicting them (PodDisruptionBudgets are bypassed).
    pub disable_eviction: bool,
    /// Grace period for the pods; `None` keeps each pod's own.
    pub grace_period_seconds: Option<u32>,
    /// Keep retrying evictions refused by a PodDisruptionBudget until this deadline;
    /// `None` tries once.
    pub timeout: Option<Duration>,
}

impl Default for DrainOptions {
    fn default() -> Self {
        Self {
            ignore_daemonsets: true,
            delete_emptydir_data: true,
            force: true,
            disable_eviction: false,
            grace_period_seconds: None,
            timeout: None,
        }
    }
}

/// Why `opts` forbid removing `pod`, if they do (checked before anything changes).
pub fn blocked_reason(pod: &Pod, opts: &DrainOptions) -> Option<&'static str> {
    let owners = pod.metadata.owner_references.as_deref().unwrap_or_default();
    if !opts.ignore_daemonsets && owners.iter().any(|r| r.kind == "DaemonSet") {
        return Some("managed by a DaemonSet (set ignoreDaemonSets)");
    }
    if skip_reason(pod).is_some() {
        return None;
    }
    if !opts.force && !owners.iter().any(|r| r.controller == Some(true)) {
        return Some("not managed by a controller (set force)");
    }
    let empty_dir =
        pod.spec.as_ref().and_then(|s| s.volumes.as_ref()).is_some_and(|v| v.iter().any(|v| v.empty_dir.is_some()));
    if !opts.delete_emptydir_data && empty_dir {
        return Some("uses emptyDir data (set deleteEmptyDirData)");
    }
    None
}

fn err(e: kube::Error) -> NodeError {
    NodeError::Kube(e.to_string())
}

/// Result of a drain.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct DrainReport {
    pub evicted: Vec<String>,
    pub skipped: Vec<String>,
    /// Pods whose eviction was refused (PodDisruptionBudget), `namespace/name: reason`.
    pub failed: Vec<String>,
}

/// Sets `spec.unschedulable`.
pub async fn set_unschedulable(client: &kube::Client, node: &str, unschedulable: bool) -> Result<(), NodeError> {
    let nodes: Api<Node> = Api::all(client.clone());
    let patch = serde_json::json!({ "spec": { "unschedulable": unschedulable } });
    nodes.patch(node, &PatchParams::default(), &Patch::Merge(&patch)).await.map_err(err)?;
    Ok(())
}

/// Why a pod is left alone by a drain, if it is.
pub fn skip_reason(pod: &Pod) -> Option<&'static str> {
    let meta = &pod.metadata;
    if meta.annotations.as_ref().is_some_and(|a| a.contains_key("kubernetes.io/config.mirror")) {
        return Some("static pod");
    }
    if meta.owner_references.as_ref().is_some_and(|o| o.iter().any(|r| r.kind == "DaemonSet")) {
        return Some("managed by a DaemonSet");
    }
    let phase = pod.status.as_ref().and_then(|s| s.phase.as_deref());
    if matches!(phase, Some("Succeeded" | "Failed")) {
        return Some("finished");
    }
    None
}

/// Cordons the node and evicts its pods (eviction API, so PodDisruptionBudgets apply).
pub async fn drain(client: &kube::Client, node: &str) -> Result<DrainReport, NodeError> {
    drain_with(client, node, &DrainOptions::default()).await
}

fn pod_id(pod: &Pod) -> String {
    format!(
        "{}/{}",
        pod.metadata.namespace.as_deref().unwrap_or_default(),
        pod.metadata.name.as_deref().unwrap_or_default()
    )
}

/// [`drain`] with options. Pods the options forbid removing make it fail with
/// [`NodeError::Blocked`] before the node is cordoned.
pub async fn drain_with(client: &kube::Client, node: &str, opts: &DrainOptions) -> Result<DrainReport, NodeError> {
    let pods: Api<Pod> = Api::all(client.clone());
    let list = pods.list(&ListParams::default().fields(&format!("spec.nodeName={node}"))).await.map_err(err)?;
    let blocked: Vec<String> =
        list.items.iter().filter_map(|p| blocked_reason(p, opts).map(|why| format!("{}: {why}", pod_id(p)))).collect();
    if !blocked.is_empty() {
        return Err(NodeError::Blocked(blocked));
    }
    set_unschedulable(client, node, true).await?;
    let deadline = opts.timeout.map(|t| Instant::now() + t);
    let delete = DeleteParams { grace_period_seconds: opts.grace_period_seconds, ..Default::default() };
    let mut report = DrainReport::default();
    for pod in list.items {
        let ns = pod.metadata.namespace.clone().unwrap_or_default();
        let name = pod.metadata.name.clone().unwrap_or_default();
        let id = pod_id(&pod);
        if let Some(why) = skip_reason(&pod) {
            report.skipped.push(format!("{id}: {why}"));
            continue;
        }
        let api: Api<Pod> = Api::namespaced(client.clone(), &ns);
        loop {
            let result = if opts.disable_eviction {
                api.delete(&name, &delete).await.map(|_| ())
            } else {
                let params = EvictParams { delete_options: Some(delete.clone()), ..Default::default() };
                api.evict(&name, &params).await.map(|_| ())
            };
            match result {
                Ok(()) => report.evicted.push(id.clone()),
                Err(kube::Error::Api(s)) if s.code == 404 => {}
                // 429: a PodDisruptionBudget refuses it for now; retry until the deadline.
                Err(kube::Error::Api(s)) if s.code == 429 && deadline.is_some_and(|d| Instant::now() < d) => {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    continue;
                }
                Err(e) => report.failed.push(format!("{id}: {e}")),
            }
            break;
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use k8s_openapi::apimachinery::pkg::apis::meta::v1::OwnerReference;

    fn pod(owner: Option<&str>, mirror: bool, phase: &str) -> Pod {
        let mut p = Pod::default();
        p.metadata.owner_references = owner.map(|k| {
            vec![OwnerReference {
                kind: k.into(),
                name: "o".into(),
                api_version: "apps/v1".into(),
                uid: "u".into(),
                ..Default::default()
            }]
        });
        if mirror {
            p.metadata.annotations = Some([("kubernetes.io/config.mirror".to_owned(), "x".to_owned())].into());
        }
        p.status = Some(k8s_openapi::api::core::v1::PodStatus { phase: Some(phase.into()), ..Default::default() });
        p
    }

    #[test]
    fn options_block_before_draining() {
        let strict =
            DrainOptions { ignore_daemonsets: false, delete_emptydir_data: false, force: false, ..Default::default() };
        let mut managed = pod(Some("ReplicaSet"), false, "Running");
        managed.metadata.owner_references.as_mut().unwrap()[0].controller = Some(true);
        assert_eq!(blocked_reason(&managed, &strict), None);
        assert!(blocked_reason(&pod(Some("DaemonSet"), false, "Running"), &strict).unwrap().contains("DaemonSet"));
        assert_eq!(blocked_reason(&pod(Some("DaemonSet"), false, "Running"), &DrainOptions::default()), None);
        assert!(blocked_reason(&pod(None, false, "Running"), &strict).unwrap().contains("controller"));
        assert_eq!(blocked_reason(&pod(None, true, "Running"), &strict), None, "static pods are skipped, not blocking");
        assert_eq!(blocked_reason(&pod(None, false, "Succeeded"), &strict), None);
        let mut scratch = managed.clone();
        scratch.spec = Some(k8s_openapi::api::core::v1::PodSpec {
            volumes: Some(vec![k8s_openapi::api::core::v1::Volume {
                name: "tmp".into(),
                empty_dir: Some(Default::default()),
                ..Default::default()
            }]),
            ..Default::default()
        });
        assert!(blocked_reason(&scratch, &strict).unwrap().contains("emptyDir"));
        assert_eq!(blocked_reason(&scratch, &DrainOptions::default()), None);
    }

    #[test]
    fn drain_skips() {
        assert_eq!(skip_reason(&pod(Some("DaemonSet"), false, "Running")), Some("managed by a DaemonSet"));
        assert_eq!(skip_reason(&pod(None, true, "Running")), Some("static pod"));
        assert_eq!(skip_reason(&pod(None, false, "Succeeded")), Some("finished"));
        assert_eq!(skip_reason(&pod(Some("ReplicaSet"), false, "Running")), None);
    }
}
