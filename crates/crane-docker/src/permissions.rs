//! Maps Docker Engine API calls to RBAC permissions (ADR 0007). Unknown mutating calls
//! require `EnvironmentManage` (deny by default for non-administrators).

use crane_core::rbac::Permission;
use http::Method;

/// Strips an optional API version prefix (`/v1.45`) and returns path segments.
fn segments(path: &str) -> Vec<&str> {
    let mut segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if segs.first().is_some_and(|s| s.starts_with('v') && s[1..].chars().all(|c| c.is_ascii_digit() || c == '.')) {
        segs.remove(0);
    }
    segs
}

/// Permission required for `method path` on the Docker API.
pub fn required(method: &Method, path: &str) -> Permission {
    use Permission::*;
    let s = segments(path);
    let first = s.first().copied().unwrap_or("");
    let last = s.last().copied().unwrap_or("");
    let read = *method == Method::GET || *method == Method::HEAD;

    if read {
        return match (first, last) {
            ("containers", "logs") | ("services", "logs") | ("tasks", "logs") => Logs,
            ("containers", "archive") | ("containers", "export") => Exec,
            ("secrets", _) | ("configs", _) => SecretRead,
            ("images", "get") => Create,
            _ => ResourceRead,
        };
    }
    if *method == Method::DELETE {
        return Delete;
    }
    if *method != Method::POST && *method != Method::PUT {
        return EnvironmentManage;
    }
    match (first, s.len(), last) {
        (_, _, "prune") => Delete,
        ("containers", 3, "exec" | "attach") | ("exec", _, _) => Exec,
        ("containers", 3, "archive") => Exec,
        ("containers", 2, "create") => Create,
        (
            "containers",
            3,
            "start" | "stop" | "restart" | "kill" | "pause" | "unpause" | "wait" | "resize" | "rename" | "update",
        ) => Operate,
        ("images", 2, "create" | "load") | ("build", _, _) | ("commit", _, _) => Create,
        ("images", 3, "tag") => Create,
        ("images", 3, "push") => RegistryUse,
        ("networks" | "volumes" | "secrets" | "configs" | "services", 2, "create") => Create,
        ("networks", 3, "connect" | "disconnect") => Operate,
        ("services", 3, "update") => Operate,
        ("auth", _, _) => RegistryUse,
        _ => EnvironmentManage,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Permission::*;

    fn p(m: Method, path: &str) -> Permission {
        required(&m, path)
    }

    #[test]
    fn reads() {
        assert_eq!(p(Method::GET, "/containers/json"), ResourceRead);
        assert_eq!(p(Method::GET, "/v1.45/containers/json"), ResourceRead);
        assert_eq!(p(Method::GET, "/containers/abc/logs"), Logs);
        assert_eq!(p(Method::GET, "/secrets"), SecretRead);
        assert_eq!(p(Method::HEAD, "/_ping"), ResourceRead);
    }

    #[test]
    fn mutations() {
        assert_eq!(p(Method::POST, "/v1.45/containers/create"), Create);
        assert_eq!(p(Method::POST, "/containers/abc/start"), Operate);
        assert_eq!(p(Method::POST, "/containers/abc/exec"), Exec);
        assert_eq!(p(Method::POST, "/exec/xyz/start"), Exec);
        assert_eq!(p(Method::DELETE, "/containers/abc"), Delete);
        assert_eq!(p(Method::POST, "/containers/prune"), Delete);
        assert_eq!(p(Method::POST, "/images/create"), Create);
        assert_eq!(p(Method::POST, "/images/nginx/push"), RegistryUse);
        assert_eq!(p(Method::POST, "/swarm/init"), EnvironmentManage);
        assert_eq!(p(Method::POST, "/plugins/pull"), EnvironmentManage);
        assert_eq!(p(Method::PATCH, "/anything"), EnvironmentManage);
    }

    #[test]
    fn version_prefix_detection_is_strict() {
        // A container literally named "v1" must not be stripped as a version.
        assert_eq!(p(Method::POST, "/containers/v1/start"), Operate);
        assert_eq!(segments("/v1.45/info"), vec!["info"]);
        assert_eq!(segments("/volumes"), vec!["volumes"]);
    }
}
