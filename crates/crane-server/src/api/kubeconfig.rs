//! `GET /api/kubernetes/config`: a kubeconfig whose clusters are this server's
//! Kubernetes proxy (`/api/endpoints/{id}/kubernetes`), authenticated with the caller's
//! own credential. kubectl then gets exactly the caller's RBAC and namespace access.

use axum::extract::{RawQuery, State};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::{IntoResponse, Response};
use serde_json::json;

use super::auth::{Auth, raw_credential};
use super::environments::access;
use super::error::{ApiError, ApiResult};
use crate::state::AppState;

/// Ids from `ids=1&ids=2`, `ids[]=1` or `ids=1,2`; empty means all.
fn ids(query: Option<&str>, key: &str) -> Vec<i64> {
    let Some(q) = query else { return vec![] };
    url::form_urlencoded::parse(q.as_bytes())
        .filter(|(k, _)| k == key || *k == format!("{key}[]"))
        .flat_map(|(_, v)| v.split(',').filter_map(|x| x.trim().parse().ok()).collect::<Vec<i64>>())
        .collect()
}

/// Base URL clients reach us at: `--public-url`, else the request's host and scheme.
fn base_url(state: &AppState, headers: &HeaderMap, authority: Option<&str>, over_tls: bool) -> ApiResult<String> {
    if let Some(u) = &state.config().public_url {
        return Ok(u.trim_end_matches('/').to_owned());
    }
    let host = headers
        .get("x-forwarded-host")
        .or_else(|| headers.get(header::HOST))
        .and_then(|v| v.to_str().ok())
        .or(authority) // HTTP/2 carries the host in :authority
        .filter(|h| {
            !h.is_empty() && h.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']'))
        })
        .ok_or_else(|| ApiError::bad_request("Cannot tell this server's address; set --public-url"))?;
    let forwarded = headers.get("x-forwarded-proto").and_then(|v| v.to_str().ok());
    let proto = if over_tls || forwarded == Some("https") { "https" } else { "http" };
    Ok(format!("{proto}://{host}"))
}

fn name(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c.to_ascii_lowercase() } else { '-' }).collect()
}

pub async fn kubeconfig(
    State(state): State<AppState>,
    auth: Auth,
    RawQuery(query): RawQuery,
    over_tls: Option<axum::Extension<crate::tls::OverTls>>,
    uri: axum::http::Uri,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let wanted = ids(query.as_deref(), "ids");
    let excluded = ids(query.as_deref(), "excludeIds");
    let token = raw_credential(&headers).ok_or_else(ApiError::unauthorized)?;
    let base = base_url(&state, &headers, uri.authority().map(|a| a.as_str()), over_tls.is_some())?;
    if base.starts_with("http://") {
        // kubectl never sends bearer tokens over plain HTTP.
        return Err(ApiError::bad_request(
            "kubectl needs HTTPS: download the kubeconfig over https:// (port 9443) or set --public-url",
        ));
    }
    // Our generated certificate is self-signed; a configured one is verified.
    let insecure =
        base.starts_with("https://") && state.config().tls_cert.is_none() && state.config().public_url.is_none();
    let mut clusters = Vec::new();
    let mut contexts = Vec::new();
    for env in state.store().environments().await? {
        if !env.kind.is_kubernetes()
            || (!wanted.is_empty() && !wanted.contains(&env.id))
            || excluded.contains(&env.id)
            || !access(&state, &auth, &env).await?.has_any()
        {
            continue;
        }
        let n = format!("crane-{}-{}", env.id, name(&env.name));
        let mut cluster = json!({"server": format!("{base}/api/endpoints/{}/kubernetes", env.id)});
        if insecure {
            cluster["insecure-skip-tls-verify"] = true.into();
        }
        clusters.push(json!({"name": n, "cluster": cluster}));
        contexts.push(json!({"name": n, "context": {"cluster": n, "user": "crane-user", "namespace": "default"}}));
    }
    if clusters.is_empty() {
        return Err(ApiError::not_found("No Kubernetes environment available"));
    }
    let current = contexts[0]["name"].clone();
    let doc = json!({
        "apiVersion": "v1",
        "kind": "Config",
        "clusters": clusters,
        "contexts": contexts,
        "current-context": current,
        "users": [{"name": "crane-user", "user": {"token": token}}],
    });
    let yaml = serde_yaml_ng::to_string(&doc).map_err(ApiError::internal)?;
    let mut res = yaml.into_response();
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/yaml"));
    res.headers_mut()
        .insert(header::CONTENT_DISPOSITION, HeaderValue::from_static("attachment; filename=\"kubeconfig.yaml\""));
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(res)
}

#[cfg(test)]
#[test]
fn id_lists() {
    assert_eq!(ids(Some("ids=1&ids=2"), "ids"), [1, 2]);
    assert_eq!(ids(Some("ids%5B%5D=3&excludeIds=4"), "ids"), [3]);
    assert_eq!(ids(Some("ids=5,6"), "ids"), [5, 6]);
    assert!(ids(None, "ids").is_empty());
}
