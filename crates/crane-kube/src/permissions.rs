//! Maps Kubernetes API calls to RBAC permissions (ADR 0007).

use crane_core::rbac::Permission;
use http::Method;

/// Resource and subresource of an API path (`/api/v1/namespaces/x/pods/y/log` →
/// `("pods", Some("log"))`).
pub fn resource_of(path: &str) -> (Option<String>, Option<String>) {
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    // Skip api prefix: /api/v1/... or /apis/group/version/...
    let rest: &[&str] = match segs.first() {
        Some(&"api") if segs.len() >= 2 => &segs[2..],
        Some(&"apis") if segs.len() >= 3 => &segs[3..],
        _ => return (None, None),
    };
    let rest: &[&str] = if rest.first() == Some(&"namespaces") && rest.len() >= 3 { &rest[2..] } else { rest };
    (rest.first().map(|s| s.to_string()), rest.get(2).map(|s| s.to_string()))
}

/// Permission required for `method path` on the Kubernetes API.
pub fn required(method: &Method, path: &str) -> Permission {
    use Permission::*;
    let (resource, sub) = resource_of(path);
    let resource = resource.as_deref().unwrap_or("");
    let sub = sub.as_deref();
    match (method.as_str(), resource, sub) {
        (_, "pods", Some("exec" | "attach" | "portforward")) => Exec,
        ("GET" | "HEAD", "pods", Some("log")) => Logs,
        ("GET" | "HEAD", "secrets", _) => SecretRead,
        ("GET" | "HEAD", _, _) => ResourceRead,
        ("DELETE", "namespaces", None) => KubernetesNamespaceManage,
        ("POST", "namespaces", None) => KubernetesNamespaceManage,
        ("DELETE", _, _) => Delete,
        ("POST", "", _) => EnvironmentManage,
        ("POST", _, _) => Create,
        ("PUT" | "PATCH", _, Some("scale")) => Operate,
        ("PUT" | "PATCH", "nodes", _) => EnvironmentManage,
        ("PUT" | "PATCH", "namespaces" | "resourcequotas" | "limitranges", _) => KubernetesNamespaceManage,
        ("PUT" | "PATCH", "roles" | "rolebindings" | "clusterroles" | "clusterrolebindings", _) => EnvironmentManage,
        ("PUT" | "PATCH", _, _) => Create,
        _ => EnvironmentManage,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Permission::*;

    #[test]
    fn resource_parsing() {
        assert_eq!(resource_of("/api/v1/namespaces/default/pods/web/log"), (Some("pods".into()), Some("log".into())));
        assert_eq!(resource_of("/apis/apps/v1/namespaces/a/deployments/b/scale").1.as_deref(), Some("scale"));
        assert_eq!(resource_of("/api/v1/namespaces").0.as_deref(), Some("namespaces"));
        assert_eq!(resource_of("/api/v1/namespaces/x").0.as_deref(), Some("namespaces"));
        assert_eq!(resource_of("/api/v1/nodes").0.as_deref(), Some("nodes"));
        assert_eq!(resource_of("/version"), (None, None));
    }

    #[test]
    fn mapping() {
        let p = |m: Method, path: &str| required(&m, path);
        assert_eq!(p(Method::GET, "/api/v1/pods"), ResourceRead);
        assert_eq!(p(Method::GET, "/api/v1/namespaces/a/secrets"), SecretRead);
        assert_eq!(p(Method::GET, "/api/v1/namespaces/a/pods/b/log"), Logs);
        assert_eq!(p(Method::POST, "/api/v1/namespaces/a/pods/b/exec"), Exec);
        assert_eq!(p(Method::GET, "/api/v1/namespaces/a/pods/b/exec"), Exec);
        assert_eq!(p(Method::POST, "/apis/apps/v1/namespaces/a/deployments"), Create);
        assert_eq!(p(Method::PATCH, "/apis/apps/v1/namespaces/a/deployments/b/scale"), Operate);
        assert_eq!(p(Method::DELETE, "/api/v1/namespaces/a/pods/b"), Delete);
        assert_eq!(p(Method::POST, "/api/v1/namespaces"), KubernetesNamespaceManage);
        assert_eq!(p(Method::DELETE, "/api/v1/namespaces/a"), KubernetesNamespaceManage);
        assert_eq!(p(Method::PATCH, "/api/v1/nodes/n1"), EnvironmentManage);
        assert_eq!(p(Method::POST, "/apis/rbac.authorization.k8s.io/v1/clusterrolebindings"), Create);
        assert_eq!(p(Method::GET, "/version"), ResourceRead);
        // StatefulSet, CronJob and Job pages.
        assert_eq!(p(Method::PATCH, "/apis/apps/v1/namespaces/a/statefulsets/db/scale"), Operate);
        assert_eq!(p(Method::PATCH, "/apis/apps/v1/namespaces/a/statefulsets/db"), Create);
        assert_eq!(p(Method::PATCH, "/apis/batch/v1/namespaces/a/cronjobs/c"), Create);
        assert_eq!(p(Method::POST, "/apis/batch/v1/namespaces/a/jobs"), Create);
        assert_eq!(p(Method::DELETE, "/apis/batch/v1/namespaces/a/jobs/j"), Delete);
        assert_eq!(p(Method::GET, "/apis/batch/v1/jobs"), ResourceRead);
    }
}
