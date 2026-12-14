//! Node maintenance: cordon/uncordon and drain (cordon, then evict every pod that is
//! not managed by a DaemonSet and is not a static/mirror pod).

use k8s_openapi::api::core::v1::{Node, Pod};
use kube::api::{Api, EvictParams, ListParams, Patch, PatchParams};
use serde::Serialize;

#[derive(Debug, thiserror::Error)]
pub enum NodeError {
    #[error("{0}")]
    Kube(String),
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
    set_unschedulable(client, node, true).await?;
    let pods: Api<Pod> = Api::all(client.clone());
    let list = pods.list(&ListParams::default().fields(&format!("spec.nodeName={node}"))).await.map_err(err)?;
    let mut report = DrainReport::default();
    for pod in list.items {
        let ns = pod.metadata.namespace.clone().unwrap_or_default();
        let name = pod.metadata.name.clone().unwrap_or_default();
        let id = format!("{ns}/{name}");
        if let Some(why) = skip_reason(&pod) {
            report.skipped.push(format!("{id}: {why}"));
            continue;
        }
        let api: Api<Pod> = Api::namespaced(client.clone(), &ns);
        match api.evict(&name, &EvictParams::default()).await {
            Ok(_) => report.evicted.push(id),
            Err(kube::Error::Api(s)) if s.code == 404 => {}
            Err(e) => report.failed.push(format!("{id}: {e}")),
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
    fn drain_skips() {
        assert_eq!(skip_reason(&pod(Some("DaemonSet"), false, "Running")), Some("managed by a DaemonSet"));
        assert_eq!(skip_reason(&pod(None, true, "Running")), Some("static pod"));
        assert_eq!(skip_reason(&pod(None, false, "Succeeded")), Some("finished"));
        assert_eq!(skip_reason(&pod(Some("ReplicaSet"), false, "Running")), None);
    }
}
