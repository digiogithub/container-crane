//! Cluster clients.

#[derive(Debug, thiserror::Error)]
pub enum ClusterError {
    #[error("invalid kubeconfig: {0}")]
    Kubeconfig(String),
    #[error("not running inside a cluster: {0}")]
    InCluster(String),
    #[error("cannot build client: {0}")]
    Client(String),
}

/// Configuration of the pod's service account (`KubernetesLocal` environments).
pub fn in_cluster_config() -> Result<kube::Config, ClusterError> {
    kube::Config::incluster().map_err(|e| ClusterError::InCluster(e.to_string()))
}

/// Client using the pod's service account (`KubernetesLocal` environments).
pub fn in_cluster() -> Result<kube::Client, ClusterError> {
    client(in_cluster_config()?)
}

/// Configuration from kubeconfig YAML (current context).
pub async fn kubeconfig_config(yaml: &str) -> Result<kube::Config, ClusterError> {
    let kc = kube::config::Kubeconfig::from_yaml(yaml).map_err(|e| ClusterError::Kubeconfig(e.to_string()))?;
    kube::Config::from_custom_kubeconfig(kc, &kube::config::KubeConfigOptions::default())
        .await
        .map_err(|e| ClusterError::Kubeconfig(e.to_string()))
}

/// Client from kubeconfig YAML (`KubernetesKubeconfig` environments). Uses the current
/// context. Must be called inside a tokio runtime.
pub async fn from_kubeconfig(yaml: &str) -> Result<kube::Client, ClusterError> {
    client(kubeconfig_config(yaml).await?)
}

///
/// kube-rs retries 429/503/504 answers by default (up to 15 times, with backoff up to
/// minutes). That is off here: these clients serve interactive requests and the API
/// proxy, which must pass such answers through at once (an aggregated API whose backend
/// is down, such as metrics-server, answers 503 and would otherwise hang the request).
pub fn client(mut cfg: kube::Config) -> Result<kube::Client, ClusterError> {
    cfg.default_retry = false;
    kube::Client::try_from(cfg).map_err(|e| ClusterError::Client(e.to_string()))
}

/// Validates kubeconfig YAML without connecting; returns the server URL of the current
/// context.
pub fn validate_kubeconfig(yaml: &str) -> Result<String, ClusterError> {
    let kc = kube::config::Kubeconfig::from_yaml(yaml).map_err(|e| ClusterError::Kubeconfig(e.to_string()))?;
    let ctx_name = kc.current_context.clone().ok_or_else(|| ClusterError::Kubeconfig("no current-context".into()))?;
    let ctx = kc
        .contexts
        .iter()
        .find(|c| c.name == ctx_name)
        .and_then(|c| c.context.as_ref())
        .ok_or_else(|| ClusterError::Kubeconfig("current context not found".into()))?;
    let cluster = kc
        .clusters
        .iter()
        .find(|c| c.name == ctx.cluster)
        .and_then(|c| c.cluster.as_ref())
        .ok_or_else(|| ClusterError::Kubeconfig("cluster of current context not found".into()))?;
    cluster.server.clone().ok_or_else(|| ClusterError::Kubeconfig("cluster has no server".into()))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub const KC: &str = r#"
apiVersion: v1
kind: Config
current-context: dev
clusters:
- name: dev
  cluster:
    server: http://127.0.0.1:6443
contexts:
- name: dev
  context:
    cluster: dev
    user: dev
users:
- name: dev
  user:
    token: abc
"#;

    #[test]
    fn validates_kubeconfig() {
        assert_eq!(validate_kubeconfig(KC).unwrap(), "http://127.0.0.1:6443");
        assert!(validate_kubeconfig("not: [yaml").is_err());
        assert!(validate_kubeconfig("apiVersion: v1\nkind: Config\n").is_err());
    }

    #[tokio::test]
    async fn builds_client_from_kubeconfig() {
        assert!(from_kubeconfig(KC).await.is_ok());
    }
}
