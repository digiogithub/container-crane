//! Namespace scoping of Kubernetes API calls for users restricted to a set of
//! namespaces (ADR 0007). Pure: classifies a request and filters list responses.

use std::collections::BTreeSet;

use http::Method;

/// What a request touches, from the point of view of namespace access.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reach {
    /// API discovery and version endpoints.
    Discovery,
    /// Anything under `.../namespaces/{ns}/...`, or the namespace object itself.
    Namespace(String),
    /// `GET /api/v1/namespaces`: returned list must be filtered by name.
    NamespaceList,
    /// Read of a cluster-scoped resource harmless to show (nodes, storage classes…).
    ClusterInfo,
    /// Cluster-wide list of a namespaced resource (`/api/v1/pods`): filter by namespace.
    ClusterList,
    /// Anything else cluster-scoped: managers only.
    Cluster,
}

/// Cluster-scoped kinds a namespace-restricted user may read.
const CLUSTER_INFO: &[&str] =
    &["nodes", "storageclasses", "ingressclasses", "runtimeclasses", "priorityclasses", "csidrivers"];

/// Cluster-scoped kinds: listing them is not a "cluster-wide list of namespaced items".
const CLUSTER_SCOPED: &[&str] = &[
    "nodes",
    "namespaces",
    "persistentvolumes",
    "storageclasses",
    "ingressclasses",
    "runtimeclasses",
    "priorityclasses",
    "csidrivers",
    "csinodes",
    "clusterroles",
    "clusterrolebindings",
    "customresourcedefinitions",
    "apiservices",
    "mutatingwebhookconfigurations",
    "validatingwebhookconfigurations",
    "certificatesigningrequests",
    "volumeattachments",
    "componentstatuses",
];

/// Whether the query asks for a watch. The API server parses `watch` as a Go boolean
/// (`1`, `t`, `T`, `TRUE`, `true`, `True`, ...), so anything but an explicit false value
/// counts: a watch taken for a list would stream past the list filter.
fn is_watch(query: Option<&str>) -> bool {
    query.is_some_and(|q| {
        q.split('&').any(|kv| {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            k == "watch" && !matches!(v, "0" | "f" | "F" | "false" | "FALSE" | "False")
        })
    })
}

/// Classifies `method path?query`. Returns `None` when the request cannot be allowed to a
/// namespace-restricted user at all (writes outside a namespace, cluster-wide watches).
pub fn classify(method: &Method, path: &str, query: Option<&str>) -> Option<Reach> {
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let rest: &[&str] = match segs.as_slice() {
        [] | ["version", ..] | ["openapi", ..] => return Some(Reach::Discovery),
        ["api"] | ["api", _] | ["apis"] | ["apis", _] | ["apis", _, _] => return Some(Reach::Discovery),
        ["api", _, rest @ ..] => rest,
        ["apis", _, _, rest @ ..] => rest,
        _ => return None,
    };
    let read = matches!(*method, Method::GET | Method::HEAD);
    match rest {
        ["namespaces", ns, ..] => Some(Reach::Namespace((*ns).to_owned())),
        ["namespaces"] if read && !is_watch(query) => Some(Reach::NamespaceList),
        [kind, ..] if read && CLUSTER_INFO.contains(kind) => Some(Reach::ClusterInfo),
        [kind] if read && !is_watch(query) && !CLUSTER_SCOPED.contains(kind) => Some(Reach::ClusterList),
        _ => Some(Reach::Cluster),
    }
}

/// Keeps the `items` of a Kubernetes list whose namespace (or, for namespace lists,
/// name) is in `allowed`. Items without the field are dropped. Returns `None` when the
/// body is not a JSON list.
pub fn filter_list(body: &[u8], allowed: &BTreeSet<String>, by_name: bool) -> Option<Vec<u8>> {
    let mut v: serde_json::Value = serde_json::from_slice(body).ok()?;
    let items = v.get_mut("items")?.as_array_mut()?;
    let field = if by_name { "name" } else { "namespace" };
    items.retain(|it| {
        it.get("metadata").and_then(|m| m.get(field)).and_then(|n| n.as_str()).is_some_and(|n| allowed.contains(n))
    });
    serde_json::to_vec(&v).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(m: Method, p: &str) -> Option<Reach> {
        let (path, q) = p.split_once('?').map_or((p, None), |(a, b)| (a, Some(b)));
        classify(&m, path, q)
    }

    #[test]
    fn classification() {
        use Reach::*;
        assert_eq!(c(Method::GET, "/version"), Some(Discovery));
        assert_eq!(c(Method::GET, "/apis/apps/v1"), Some(Discovery));
        assert_eq!(c(Method::GET, "/api/v1/namespaces/team-a/pods"), Some(Namespace("team-a".into())));
        assert_eq!(c(Method::DELETE, "/api/v1/namespaces/team-a"), Some(Namespace("team-a".into())));
        assert_eq!(c(Method::PATCH, "/apis/apps/v1/namespaces/b/deployments/x/scale"), Some(Namespace("b".into())));
        assert_eq!(c(Method::GET, "/api/v1/namespaces"), Some(NamespaceList));
        assert_eq!(c(Method::GET, "/api/v1/namespaces?watch=true"), Some(Cluster));
        assert_eq!(c(Method::POST, "/api/v1/namespaces"), Some(Cluster));
        assert_eq!(c(Method::GET, "/api/v1/nodes"), Some(ClusterInfo));
        assert_eq!(c(Method::PATCH, "/api/v1/nodes/n1"), Some(Cluster));
        assert_eq!(c(Method::GET, "/api/v1/pods"), Some(ClusterList));
        assert_eq!(c(Method::GET, "/apis/apps/v1/deployments?limit=5"), Some(ClusterList));
        assert_eq!(c(Method::GET, "/api/v1/pods?watch=1"), Some(Cluster));
        for q in ["watch=True", "watch=t", "watch=TRUE", "watch", "watch=", "limit=5&watch=T"] {
            assert_eq!(c(Method::GET, &format!("/api/v1/pods?{q}")), Some(Cluster), "{q}");
        }
        for q in ["watch=false", "watch=0", "watch=F", "watchy=true"] {
            assert_eq!(c(Method::GET, &format!("/api/v1/pods?{q}")), Some(ClusterList), "{q}");
        }
        assert_eq!(c(Method::GET, "/api/v1/persistentvolumes"), Some(Cluster));
        assert_eq!(c(Method::GET, "/apis/rbac.authorization.k8s.io/v1/clusterroles"), Some(Cluster));
        assert_eq!(c(Method::GET, "/metrics"), None);
    }

    #[test]
    fn list_filtering() {
        let allowed: BTreeSet<String> = ["a".to_owned()].into();
        let body = br#"{"kind":"PodList","items":[{"metadata":{"name":"p1","namespace":"a"}},{"metadata":{"name":"p2","namespace":"b"}},{"metadata":{"name":"n"}}]}"#;
        let out: serde_json::Value = serde_json::from_slice(&filter_list(body, &allowed, false).unwrap()).unwrap();
        assert_eq!(out["items"].as_array().unwrap().len(), 1);
        assert_eq!(out["items"][0]["metadata"]["name"], "p1");
        let ns = br#"{"items":[{"metadata":{"name":"a"}},{"metadata":{"name":"kube-system"}}]}"#;
        let out: serde_json::Value = serde_json::from_slice(&filter_list(ns, &allowed, true).unwrap()).unwrap();
        assert_eq!(out["items"].as_array().unwrap().len(), 1);
        assert!(filter_list(b"not json", &allowed, false).is_none());
    }
}
