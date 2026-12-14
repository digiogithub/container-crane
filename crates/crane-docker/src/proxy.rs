//! Reverse proxy to an engine's HTTP API.
//!
//! Streams request and response bodies (logs, events, image pulls) without buffering,
//! drops hop-by-hop headers and the caller's credentials, and refuses paths that try to
//! escape the API root.

use http::header::{self, HeaderMap, HeaderName};
use http::{Request, Response, Uri};
use hyper::body::Incoming;

use crate::engine::{EngineAddr, EngineClient};

#[derive(Debug, thiserror::Error)]
pub enum ProxyError {
    #[error("invalid path")]
    BadPath,
    #[error("engine unreachable: {0}")]
    Unreachable(String),
}

const HOP_BY_HOP: [&str; 8] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

/// Headers that must never reach the engine.
const CREDENTIALS: [&str; 4] = ["authorization", "x-api-key", "cookie", "x-registry-auth-crane"];

fn strip(headers: &mut HeaderMap, extra: &[&str]) {
    let listed: Vec<HeaderName> = headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .filter_map(|n| HeaderName::from_bytes(n.trim().as_bytes()).ok())
        .collect();
    for n in listed {
        headers.remove(n);
    }
    for n in HOP_BY_HOP.iter().chain(extra) {
        headers.remove(*n);
    }
}

/// Validates the forwarded path (must be absolute, no `..` segments, no encoded slashes
/// that could smuggle segments).
pub fn validate_path(path: &str) -> Result<(), ProxyError> {
    if !path.starts_with('/')
        || path.contains("/../")
        || path.ends_with("/..")
        || path.contains("%2e%2e")
        || path.contains("%2E%2E")
    {
        return Err(ProxyError::BadPath);
    }
    Ok(())
}

/// Protocol a hijacked engine call asks for (`Upgrade: tcp` for attach and exec start,
/// `h2c` for BuildKit sessions), if any.
pub fn upgrade_protocol(headers: &HeaderMap) -> Option<http::HeaderValue> {
    let wants = headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|t| t.trim().eq_ignore_ascii_case("upgrade"));
    let proto = headers.get(header::UPGRADE)?;
    let known = proto.to_str().is_ok_and(|p| p.eq_ignore_ascii_case("tcp") || p.eq_ignore_ascii_case("h2c"));
    (wants && known).then(|| proto.clone())
}

/// Forwards `req` (whose URI path is the engine-relative path, e.g. `/containers/json`)
/// to the engine and returns its response. A connection upgrade (`Upgrade: tcp`/`h2c`)
/// is passed through; the caller then joins both upgraded streams.
pub async fn forward<B>(
    client: &EngineClient<B>,
    addr: &EngineAddr,
    mut req: Request<B>,
) -> Result<Response<Incoming>, ProxyError>
where
    B: hyper::body::Body + Send + 'static + Unpin,
    B::Data: Send,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let pq = req.uri().path_and_query().map(|p| p.as_str().to_owned()).unwrap_or_else(|| "/".into());
    validate_path(req.uri().path())?;
    let uri: Uri = format!("{}{}", addr.base(), pq).parse().map_err(|_| ProxyError::BadPath)?;
    *req.uri_mut() = uri;
    let upgrade = upgrade_protocol(req.headers());
    strip(req.headers_mut(), &CREDENTIALS);
    req.headers_mut().insert(header::HOST, http::HeaderValue::from_static("docker"));
    if let Some(p) = &upgrade {
        req.headers_mut().insert(header::CONNECTION, http::HeaderValue::from_static("Upgrade"));
        req.headers_mut().insert(header::UPGRADE, p.clone());
    }
    let mut res = client.request(req).await.map_err(|e| ProxyError::Unreachable(e.to_string()))?;
    let res_upgrade = res.headers().get(header::UPGRADE).cloned();
    strip(res.headers_mut(), &[]);
    if res.status() == http::StatusCode::SWITCHING_PROTOCOLS
        && let Some(p) = res_upgrade.or(upgrade)
    {
        res.headers_mut().insert(header::CONNECTION, http::HeaderValue::from_static("Upgrade"));
        res.headers_mut().insert(header::UPGRADE, p);
    }
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upgrade_requests() {
        let mut h = HeaderMap::new();
        h.insert("connection", "Upgrade".parse().unwrap());
        h.insert("upgrade", "tcp".parse().unwrap());
        assert_eq!(upgrade_protocol(&h).unwrap(), "tcp");
        h.insert("upgrade", "websocket".parse().unwrap());
        assert!(upgrade_protocol(&h).is_none(), "only tcp and h2c");
        h.insert("upgrade", "h2c".parse().unwrap());
        h.insert("connection", "keep-alive".parse().unwrap());
        assert!(upgrade_protocol(&h).is_none(), "Connection must ask for it");
    }

    #[test]
    fn path_validation() {
        assert!(validate_path("/containers/json").is_ok());
        assert!(validate_path("/v1.45/info").is_ok());
        assert!(validate_path("containers").is_err());
        assert!(validate_path("/containers/../../etc").is_err());
        assert!(validate_path("/x/..").is_err());
        assert!(validate_path("/x/%2e%2e/y").is_err());
    }

    #[test]
    fn strips_credentials_and_hop_by_hop() {
        let mut h = HeaderMap::new();
        h.insert("authorization", "Bearer x".parse().unwrap());
        h.insert("x-api-key", "k".parse().unwrap());
        h.insert("cookie", "a=b".parse().unwrap());
        h.insert("connection", "keep-alive, x-custom".parse().unwrap());
        h.insert("x-custom", "1".parse().unwrap());
        h.insert("content-type", "application/json".parse().unwrap());
        h.insert("x-registry-auth", "e30=".parse().unwrap());
        strip(&mut h, &CREDENTIALS);
        assert_eq!(h.len(), 2, "{h:?}");
        assert!(h.contains_key("content-type") && h.contains_key("x-registry-auth"));
    }
}
