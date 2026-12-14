//! Raw Kubernetes API proxy through a kube-rs client (auth and TLS handled by the
//! client), streaming the response (watches, logs).

use bytes::Bytes;
use http::{Request, Response};

#[derive(Debug, thiserror::Error)]
pub enum ProxyError {
    #[error("invalid path")]
    BadPath,
    #[error("cluster unreachable: {0}")]
    Unreachable(String),
}

/// Validates the forwarded path.
pub fn validate_path(path: &str) -> Result<(), ProxyError> {
    if !path.starts_with('/') || path.split('/').any(|s| s == "..") || path.to_ascii_lowercase().contains("%2e%2e") {
        return Err(ProxyError::BadPath);
    }
    Ok(())
}

/// Headers forwarded to the API server; everything else (credentials, cookies, hop-by-hop)
/// is dropped.
const FORWARDED: [&str; 4] = ["content-type", "accept", "accept-encoding", "x-kubernetes-pb"];

/// Forwards a request (URI = API path + query) and returns the streamed response.
pub async fn forward(client: &kube::Client, req: Request<Bytes>) -> Result<Response<kube::client::Body>, ProxyError> {
    validate_path(req.uri().path())?;
    let (parts, body) = req.into_parts();
    let mut b = Request::builder().method(parts.method).uri(parts.uri);
    for name in FORWARDED {
        if let Some(v) = parts.headers.get(name) {
            b = b.header(name, v);
        }
    }
    let req = b.body(body.to_vec()).map_err(|_| ProxyError::BadPath)?;
    client.send(req.map(kube::client::Body::from)).await.map_err(|e| ProxyError::Unreachable(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::BodyExt;

    #[test]
    fn paths() {
        assert!(validate_path("/api/v1/pods").is_ok());
        assert!(validate_path("/api/../x").is_err());
        assert!(validate_path("api/v1").is_err());
    }

    #[tokio::test]
    async fn forwards_to_api_server_with_kubeconfig_credentials() {
        let app = axum::Router::new().route(
            "/api/v1/namespaces",
            axum::routing::get(|h: axum::http::HeaderMap| async move {
                let auth = h.get("authorization").map(|v| v.to_str().unwrap().to_owned()).unwrap_or_default();
                axum::Json(serde_json::json!({"kind": "NamespaceList", "auth": auth}))
            }),
        );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        let kc = crate::cluster::tests::KC.replace("http://127.0.0.1:6443", &format!("http://{addr}"));
        let client = crate::cluster::from_kubeconfig(&kc).await.unwrap();
        let req = Request::get("/api/v1/namespaces?limit=1")
            .header("authorization", "Bearer user-supplied")
            .header("accept", "application/json")
            .body(Bytes::new())
            .unwrap();
        let res = forward(&client, req).await.unwrap();
        assert_eq!(res.status(), 200);
        let body = res.into_body().collect().await.unwrap().to_bytes();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["kind"], "NamespaceList");
        assert_eq!(v["auth"], "Bearer abc", "kubeconfig credentials, not the caller's");
    }

    /// An aggregated API whose backend is down (metrics-server scaled to zero) answers 503:
    /// the proxy passes it through instead of retrying with backoff.
    #[tokio::test]
    async fn passes_service_unavailable_through_without_retrying() {
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = hits.clone();
        let app = axum::Router::new().route(
            "/apis/metrics.k8s.io/v1beta1/nodes",
            axum::routing::get(move || {
                counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                async { (axum::http::StatusCode::SERVICE_UNAVAILABLE, "unavailable") }
            }),
        );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        let kc = crate::cluster::tests::KC.replace("http://127.0.0.1:6443", &format!("http://{addr}"));
        let client = crate::cluster::from_kubeconfig(&kc).await.unwrap();
        let req = Request::get("/apis/metrics.k8s.io/v1beta1/nodes").body(Bytes::new()).unwrap();
        let res =
            tokio::time::timeout(std::time::Duration::from_secs(5), forward(&client, req)).await.unwrap().unwrap();
        assert_eq!(res.status(), 503);
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
}
