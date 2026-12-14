//! Web kubectl shell: a short-lived pod running as a per-user ServiceAccount whose
//! Kubernetes RBAC is generated from the user's container-crane access (ADR 0007).
//!
//! The pod never runs inside the container-crane process or container: a shell there
//! would expose the server's data and credentials.

use std::collections::BTreeSet;
use std::time::Duration;

use crane_core::rbac::{Access, Permission};
use k8s_openapi::api::core::v1::{Namespace, Pod, ServiceAccount};
use k8s_openapi::api::rbac::v1::{ClusterRole, ClusterRoleBinding, RoleBinding};
use kube::api::{Api, DeleteParams, ListParams, Patch, PatchParams, PostParams};
use serde_json::json;

use crate::apply::FIELD_MANAGER;

/// Label carried by every object made for a user's shell.
pub const USER_LABEL: &str = "crane.dev/shell-user";
const MANAGED_LABEL: &str = "app.kubernetes.io/managed-by";

/// Extra cluster roles we manage, next to the built-in `view`/`edit`/`cluster-admin`.
pub const SECRETS_READ: &str = "crane-shell-secrets-read";
pub const OPERATE: &str = "crane-shell-operate";

#[derive(Debug, thiserror::Error)]
pub enum ShellError {
    #[error("no Kubernetes access to grant")]
    NoAccess,
    #[error("{0}")]
    Kube(String),
    #[error("the shell pod did not start: {0}")]
    NotReady(String),
}

fn kube_err(what: &str) -> impl Fn(kube::Error) -> ShellError + '_ {
    move |e| ShellError::Kube(format!("{what}: {e}"))
}

/// Where a user's cluster roles apply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reach {
    Cluster,
    /// Only these namespaces (always includes `default`).
    Namespaces(BTreeSet<String>),
}

/// The Kubernetes RBAC a user's shell gets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    pub cluster_roles: Vec<&'static str>,
    pub reach: Reach,
}

/// Maps container-crane access in an environment to Kubernetes RBAC. Least privilege:
/// the shell never gets more than the API proxy would allow.
pub fn grant(access: &Access, namespaces: &BTreeSet<String>) -> Result<Grant, ShellError> {
    let has = |p| access.allows(p);
    if access.admin || has(Permission::EnvironmentManage) {
        return Ok(Grant { cluster_roles: vec!["cluster-admin"], reach: Reach::Cluster });
    }
    if !has(Permission::ResourceRead) {
        return Err(ShellError::NoAccess);
    }
    let mut roles = Vec::new();
    if has(Permission::Create) && has(Permission::Delete) {
        roles.push("edit"); // includes secrets, exec and scaling
    } else {
        roles.push("view");
        if has(Permission::SecretRead) {
            roles.push(SECRETS_READ);
        }
        if has(Permission::Operate) || has(Permission::Exec) {
            roles.push(OPERATE);
        }
    }
    let reach = if access.namespace_restricted {
        let mut ns = namespaces.clone();
        ns.insert("default".into());
        Reach::Namespaces(ns)
    } else {
        Reach::Cluster
    };
    Ok(Grant { cluster_roles: roles, reach })
}

/// What to start.
#[derive(Debug, Clone)]
pub struct ShellSpec {
    /// Namespace holding ServiceAccounts and shell pods (created when missing).
    pub namespace: String,
    pub user_id: i64,
    pub image: String,
    pub grant: Grant,
    /// Session lifetime; the pod ends itself afterwards.
    pub lifetime: Duration,
}

fn sa_name(user: i64) -> String {
    format!("crane-user-{user}")
}

fn labels(user: i64) -> serde_json::Value {
    json!({ USER_LABEL: user.to_string(), MANAGED_LABEL: "container-crane" })
}

fn managed_cluster_roles() -> [serde_json::Value; 2] {
    let rule = |groups: &[&str], resources: &[&str], verbs: &[&str]| json!({"apiGroups": groups, "resources": resources, "verbs": verbs});
    [
        json!({
            "apiVersion": "rbac.authorization.k8s.io/v1", "kind": "ClusterRole",
            "metadata": {"name": SECRETS_READ, "labels": {MANAGED_LABEL: "container-crane"}},
            "rules": [rule(&[""], &["secrets"], &["get", "list", "watch"])],
        }),
        json!({
            "apiVersion": "rbac.authorization.k8s.io/v1", "kind": "ClusterRole",
            "metadata": {"name": OPERATE, "labels": {MANAGED_LABEL: "container-crane"}},
            "rules": [
                rule(&[""], &["pods/exec", "pods/attach"], &["create", "get"]),
                rule(&[""], &["pods"], &["delete"]),
                rule(&["apps"], &["deployments", "statefulsets", "daemonsets", "replicasets"], &["patch"]),
                rule(&["apps"], &["deployments/scale", "statefulsets/scale", "replicasets/scale"], &["get", "patch", "update"]),
            ],
        }),
    ]
}

/// Builds the pod. The kubeconfig points at the in-cluster API with the projected
/// ServiceAccount token, and its default namespace is one the user may use.
pub fn pod_manifest(spec: &ShellSpec, name: &str) -> serde_json::Value {
    let default_ns = match &spec.grant.reach {
        Reach::Cluster => "default".to_owned(),
        Reach::Namespaces(ns) => ns.iter().find(|n| *n != "default").cloned().unwrap_or_else(|| "default".into()),
    };
    let sa = "/var/run/secrets/kubernetes.io/serviceaccount";
    let kubeconfig = format!(
        "apiVersion: v1\nkind: Config\nclusters:\n- name: in-cluster\n  cluster:\n    server: https://kubernetes.default.svc\n    certificate-authority: {sa}/ca.crt\nusers:\n- name: crane\n  user:\n    tokenFile: {sa}/token\ncontexts:\n- name: crane\n  context:\n    cluster: in-cluster\n    user: crane\n    namespace: {default_ns}\ncurrent-context: crane\n"
    );
    let secs = spec.lifetime.as_secs().max(60);
    json!({
        "apiVersion": "v1", "kind": "Pod",
        "metadata": {"name": name, "namespace": spec.namespace, "labels": labels(spec.user_id)},
        "spec": {
            "serviceAccountName": sa_name(spec.user_id),
            "automountServiceAccountToken": true,
            "restartPolicy": "Never",
            "activeDeadlineSeconds": secs + 60,
            "terminationGracePeriodSeconds": 0,
            "enableServiceLinks": false,
            "securityContext": {"runAsNonRoot": true, "runAsUser": 65532, "runAsGroup": 65532,
                                 "seccompProfile": {"type": "RuntimeDefault"}},
            "containers": [{
                "name": "shell",
                "image": spec.image,
                "command": ["sh", "-c", "printf '%s' \"$CRANE_KUBECONFIG\" > /tmp/kubeconfig && unset CRANE_KUBECONFIG && exec sleep \"$CRANE_LIFETIME\""],
                "env": [
                    {"name": "CRANE_KUBECONFIG", "value": kubeconfig},
                    {"name": "CRANE_LIFETIME", "value": secs.to_string()},
                    {"name": "KUBECONFIG", "value": "/tmp/kubeconfig"},
                    {"name": "HOME", "value": "/tmp"},
                    {"name": "PS1", "value": "kubectl$ "},
                ],
                "workingDir": "/tmp",
                "securityContext": {"allowPrivilegeEscalation": false, "readOnlyRootFilesystem": true,
                                     "capabilities": {"drop": ["ALL"]}},
                "resources": {"requests": {"cpu": "10m", "memory": "32Mi"}, "limits": {"cpu": "500m", "memory": "256Mi"}},
                "volumeMounts": [{"name": "tmp", "mountPath": "/tmp"}],
            }],
            "volumes": [{"name": "tmp", "emptyDir": {"sizeLimit": "64Mi"}}],
        }
    })
}

async fn apply<K>(api: &Api<K>, name: &str, obj: serde_json::Value) -> Result<(), ShellError>
where
    K: kube::Resource + Clone + serde::de::DeserializeOwned + std::fmt::Debug,
{
    api.patch(name, &PatchParams::apply(FIELD_MANAGER).force(), &Patch::Apply(obj))
        .await
        .map(|_| ())
        .map_err(kube_err(name))
}

/// Makes the user's ServiceAccount and bindings match `spec.grant`, removing
/// bindings left from earlier, wider access.
pub async fn reconcile(client: &kube::Client, spec: &ShellSpec) -> Result<(), ShellError> {
    let ns = &spec.namespace;
    let user = spec.user_id;
    let sa = sa_name(user);
    let selector = ListParams::default().labels(&format!("{USER_LABEL}={user}"));

    apply(
        &Api::<Namespace>::all(client.clone()),
        ns,
        json!({"apiVersion": "v1", "kind": "Namespace", "metadata": {"name": ns, "labels": {MANAGED_LABEL: "container-crane"}}}),
    )
    .await?;
    let roles: Api<ClusterRole> = Api::all(client.clone());
    for r in managed_cluster_roles() {
        let name = r["metadata"]["name"].as_str().unwrap_or_default().to_owned();
        apply(&roles, &name, r).await?;
    }
    apply(
        &Api::<ServiceAccount>::namespaced(client.clone(), ns),
        &sa,
        json!({"apiVersion": "v1", "kind": "ServiceAccount", "metadata": {"name": sa, "namespace": ns, "labels": labels(user)}}),
    )
    .await?;

    let subject = json!([{"kind": "ServiceAccount", "name": sa, "namespace": ns}]);
    let binding = |kind: &str, name: &str, namespace: Option<&str>, role: &str| {
        let mut meta = json!({"name": name, "labels": labels(user)});
        if let Some(n) = namespace {
            meta["namespace"] = n.into();
        }
        json!({"apiVersion": "rbac.authorization.k8s.io/v1", "kind": kind, "metadata": meta,
               "roleRef": {"apiGroup": "rbac.authorization.k8s.io", "kind": "ClusterRole", "name": role},
               "subjects": subject})
    };

    let mut want_crb = BTreeSet::new();
    let mut want_rb = BTreeSet::new(); // (namespace, name)
    let crbs: Api<ClusterRoleBinding> = Api::all(client.clone());
    for role in &spec.grant.cluster_roles {
        let name = format!("{sa}-{role}");
        match &spec.grant.reach {
            Reach::Cluster => {
                apply(&crbs, &name, binding("ClusterRoleBinding", &name, None, role)).await?;
                want_crb.insert(name);
            }
            Reach::Namespaces(list) => {
                for n in list {
                    let rbs: Api<RoleBinding> = Api::namespaced(client.clone(), n);
                    match apply(&rbs, &name, binding("RoleBinding", &name, Some(n), role)).await {
                        Ok(()) => {
                            want_rb.insert((n.clone(), name.clone()));
                        }
                        // A granted namespace that does not exist (yet) is skipped.
                        Err(e) => tracing::debug!(namespace = %n, error = %e, "shell role binding skipped"),
                    }
                }
            }
        }
    }

    for b in crbs.list(&selector).await.map_err(kube_err("cluster role bindings"))? {
        let name = b.metadata.name.unwrap_or_default();
        if !want_crb.contains(&name) {
            crbs.delete(&name, &DeleteParams::default()).await.map_err(kube_err(&name))?;
        }
    }
    let all_rbs: Api<RoleBinding> = Api::all(client.clone());
    for b in all_rbs.list(&selector).await.map_err(kube_err("role bindings"))? {
        let n = b.metadata.namespace.unwrap_or_default();
        let name = b.metadata.name.unwrap_or_default();
        if !want_rb.contains(&(n.clone(), name.clone())) {
            Api::<RoleBinding>::namespaced(client.clone(), &n)
                .delete(&name, &DeleteParams::default())
                .await
                .map_err(kube_err(&name))?;
        }
    }
    Ok(())
}

/// Reconciles RBAC, creates the pod and waits until it runs. Returns the pod name.
pub async fn start(client: &kube::Client, spec: &ShellSpec, suffix: &str) -> Result<String, ShellError> {
    reconcile(client, spec).await?;
    let pods: Api<Pod> = Api::namespaced(client.clone(), &spec.namespace);
    let name = format!("crane-shell-{}-{suffix}", spec.user_id);
    let pod: Pod = serde_json::from_value(pod_manifest(spec, &name)).map_err(|e| ShellError::Kube(e.to_string()))?;
    pods.create(&PostParams::default(), &pod).await.map_err(kube_err("shell pod"))?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
    loop {
        let p = pods.get(&name).await.map_err(kube_err(&name))?;
        let status = p.status.unwrap_or_default();
        match status.phase.as_deref() {
            Some("Running") => return Ok(name),
            Some("Failed") | Some("Succeeded") => {
                stop(client, &spec.namespace, &name).await;
                return Err(ShellError::NotReady(status.message.unwrap_or_else(|| "pod ended".into())));
            }
            _ => {}
        }
        let waiting =
            status.container_statuses.unwrap_or_default().into_iter().filter_map(|c| c.state?.waiting).find(|w| {
                matches!(w.reason.as_deref(), Some("ErrImagePull" | "ImagePullBackOff" | "CreateContainerConfigError"))
            });
        if let Some(w) = waiting {
            stop(client, &spec.namespace, &name).await;
            return Err(ShellError::NotReady(format!(
                "{}: {}",
                w.reason.unwrap_or_default(),
                w.message.unwrap_or_default()
            )));
        }
        if tokio::time::Instant::now() > deadline {
            stop(client, &spec.namespace, &name).await;
            return Err(ShellError::NotReady("timed out".into()));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// Removes every binding made for `user` (access lost). Pods still running keep
/// their token until they end; the ServiceAccount stays, bound to nothing.
pub async fn revoke(client: &kube::Client, user: i64) -> Result<(), ShellError> {
    let selector = ListParams::default().labels(&format!("{USER_LABEL}={user}"));
    let crbs: Api<ClusterRoleBinding> = Api::all(client.clone());
    for b in crbs.list(&selector).await.map_err(kube_err("cluster role bindings"))? {
        let name = b.metadata.name.unwrap_or_default();
        crbs.delete(&name, &DeleteParams::default()).await.map_err(kube_err(&name))?;
    }
    for b in Api::<RoleBinding>::all(client.clone()).list(&selector).await.map_err(kube_err("role bindings"))? {
        let (n, name) = (b.metadata.namespace.unwrap_or_default(), b.metadata.name.unwrap_or_default());
        Api::<RoleBinding>::namespaced(client.clone(), &n)
            .delete(&name, &DeleteParams::default())
            .await
            .map_err(kube_err(&name))?;
    }
    Ok(())
}

/// Deletes a shell pod (best effort).
pub async fn stop(client: &kube::Client, namespace: &str, pod: &str) {
    let pods: Api<Pod> = Api::namespaced(client.clone(), namespace);
    if let Err(e) = pods.delete(pod, &DeleteParams { grace_period_seconds: Some(0), ..Default::default() }).await {
        tracing::debug!(%pod, error = %e, "shell pod delete failed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crane_core::rbac::BuiltinRole;

    fn access(role: BuiltinRole) -> Access {
        Access {
            admin: false,
            permissions: role.permissions(),
            ownership_restricted: role.ownership_applies(),
            namespace_restricted: role.namespace_scoped(),
        }
    }

    #[test]
    fn roles_map_to_least_privilege() {
        let ns: BTreeSet<String> = ["team-a".to_owned()].into();
        let g = grant(&access(BuiltinRole::EnvironmentAdministrator), &ns).unwrap();
        assert_eq!((g.cluster_roles, g.reach), (vec!["cluster-admin"], Reach::Cluster));
        let g = grant(&access(BuiltinRole::StandardUser), &ns).unwrap();
        assert_eq!(g.cluster_roles, vec!["edit"]);
        assert_eq!(g.reach, Reach::Namespaces(["default".to_owned(), "team-a".to_owned()].into()));
        let g = grant(&access(BuiltinRole::ReadOnlyUser), &ns).unwrap();
        assert_eq!(g.cluster_roles, vec!["view"]);
        assert!(matches!(g.reach, Reach::Namespaces(_)));
        let g = grant(&access(BuiltinRole::Helpdesk), &ns).unwrap();
        assert_eq!((g.cluster_roles, g.reach), (vec!["view", SECRETS_READ], Reach::Cluster));
        let g = grant(&access(BuiltinRole::Operator), &ns).unwrap();
        assert_eq!((g.cluster_roles, g.reach), (vec!["view", OPERATE], Reach::Cluster));
        assert!(grant(&Access::default(), &ns).is_err());
        let admin = Access { admin: true, ..Access::default() };
        assert_eq!(grant(&admin, &ns).unwrap().cluster_roles, vec!["cluster-admin"]);
    }

    #[test]
    fn pod_is_locked_down() {
        let spec = ShellSpec {
            namespace: "crane-shell".into(),
            user_id: 7,
            image: "img".into(),
            grant: Grant {
                cluster_roles: vec!["view"],
                reach: Reach::Namespaces(["default".into(), "team-a".into()].into()),
            },
            lifetime: Duration::from_secs(600),
        };
        let p = pod_manifest(&spec, "crane-shell-7-x");
        assert_eq!(p["spec"]["serviceAccountName"], "crane-user-7");
        assert_eq!(p["spec"]["securityContext"]["runAsNonRoot"], true);
        let c = &p["spec"]["containers"][0];
        assert_eq!(c["securityContext"]["allowPrivilegeEscalation"], false);
        assert!(c["env"][0]["value"].as_str().unwrap().contains("namespace: team-a"));
        assert_eq!(p["spec"]["activeDeadlineSeconds"], 660);
        let _: Pod = serde_json::from_value(p).unwrap();
    }
}
