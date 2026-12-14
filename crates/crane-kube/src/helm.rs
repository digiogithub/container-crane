//! Credentials for running `helm` with a user's own Kubernetes permissions: a short-lived
//! token of the user's ServiceAccount (the one the kubectl shell uses, see
//! [`crate::shell`]) wrapped in a kubeconfig for the environment's API server.

use std::time::Duration;

use base64::Engine as _;
use k8s_openapi::api::authentication::v1::{TokenRequest, TokenRequestSpec};
use k8s_openapi::api::core::v1::ServiceAccount;
use kube::api::{Api, PostParams};
use serde_json::json;

use crate::shell::{ShellError, ShellSpec, reconcile};

/// Reconciles the user's ServiceAccount and RBAC, then issues a token for it.
pub async fn user_token(client: &kube::Client, spec: &ShellSpec, lifetime: Duration) -> Result<String, ShellError> {
    reconcile(client, spec).await?;
    let sas: Api<ServiceAccount> = Api::namespaced(client.clone(), &spec.namespace);
    let req = TokenRequest {
        spec: TokenRequestSpec { expiration_seconds: Some(lifetime.as_secs().max(600) as i64), ..Default::default() },
        ..Default::default()
    };
    let name = format!("crane-user-{}", spec.user_id);
    let res = sas
        .create_token_request(&name, &PostParams::default(), &req)
        .await
        .map_err(|e| ShellError::Kube(format!("token for {name}: {e}")))?;
    res.status.map(|s| s.token).ok_or_else(|| ShellError::Kube("token request returned no token".into()))
}

fn pem(der: &[u8]) -> String {
    let b64 = base64::engine::general_purpose::STANDARD.encode(der);
    let mut out = String::from("-----BEGIN CERTIFICATE-----\n");
    for chunk in b64.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(chunk).unwrap_or_default());
        out.push('\n');
    }
    out.push_str("-----END CERTIFICATE-----\n");
    out
}

/// Kubeconfig YAML for `token` against the API server of `cfg`.
pub fn user_kubeconfig(cfg: &kube::Config, token: &str, namespace: &str) -> String {
    let mut cluster = json!({"server": cfg.cluster_url.to_string().trim_end_matches('/')});
    if cfg.accept_invalid_certs {
        cluster["insecure-skip-tls-verify"] = json!(true);
    } else if let Some(certs) = &cfg.root_cert {
        let bundle: String = certs.iter().map(|c| pem(c)).collect();
        cluster["certificate-authority-data"] = json!(base64::engine::general_purpose::STANDARD.encode(bundle));
    }
    let doc = json!({
        "apiVersion": "v1",
        "kind": "Config",
        "clusters": [{"name": "env", "cluster": cluster}],
        "users": [{"name": "user", "user": {"token": token}}],
        "contexts": [{"name": "env", "context": {"cluster": "env", "user": "user", "namespace": namespace}}],
        "current-context": "env",
    });
    serde_yaml_ng::to_string(&doc).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kubeconfig_shape() {
        let mut cfg = kube::Config::new("https://10.0.0.1:6443/".parse().unwrap());
        cfg.root_cert = Some(vec![vec![1, 2, 3]]);
        let y = user_kubeconfig(&cfg, "tok", "apps");
        let v: serde_json::Value = serde_yaml_ng::from_str(&y).unwrap();
        assert_eq!(v["clusters"][0]["cluster"]["server"], "https://10.0.0.1:6443");
        let ca = base64::engine::general_purpose::STANDARD
            .decode(v["clusters"][0]["cluster"]["certificate-authority-data"].as_str().unwrap())
            .unwrap();
        assert!(String::from_utf8(ca).unwrap().starts_with("-----BEGIN CERTIFICATE-----\nAQID\n"));
        assert_eq!(v["users"][0]["user"]["token"], "tok");
        assert_eq!(v["contexts"][0]["context"]["namespace"], "apps");
        cfg.accept_invalid_certs = true;
        let v: serde_json::Value = serde_yaml_ng::from_str(&user_kubeconfig(&cfg, "t", "default")).unwrap();
        assert_eq!(v["clusters"][0]["cluster"]["insecure-skip-tls-verify"], true);
    }
}
