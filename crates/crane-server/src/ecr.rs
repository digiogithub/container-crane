//! Amazon ECR: registries authenticate with a short-lived token obtained from
//! `GetAuthorizationToken` (SigV4-signed with the stored access key), not with the key
//! itself. Tokens are cached per registry until five minutes before they expire.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use base64::Engine;
use serde_json::Value;

use crate::sigv4;

/// Renew a cached token this long before it expires.
const MARGIN_SECS: f64 = 300.0;

#[derive(Debug, thiserror::Error)]
pub enum EcrError {
    #[error("not an ECR address (expected <account>.dkr.ecr.<region>.amazonaws.com)")]
    Address,
    #[error("ECR request failed: {0}")]
    Transport(String),
    #[error("ECR refused the credentials (HTTP {status}): {message}")]
    Refused { status: u16, message: String },
    #[error("unexpected ECR answer: {0}")]
    Answer(&'static str),
}

/// The region of `<account>.dkr.ecr.<region>.amazonaws.com[.cn]` (scheme and path ignored).
pub fn region_of(url: &str) -> Option<String> {
    let host = url.trim().split_once("://").map_or(url.trim(), |(_, h)| h);
    let host = host.split(['/', ':']).next()?.to_ascii_lowercase();
    let labels: Vec<&str> = host.split('.').collect();
    let at = labels.iter().position(|l| *l == "ecr")?;
    if at < 2 || labels.get(at - 1) != Some(&"dkr") || labels.get(at + 2) != Some(&"amazonaws") {
        return None;
    }
    let region = labels.get(at + 1)?;
    (!region.is_empty() && region.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'))
        .then(|| (*region).to_owned())
}

/// A registry credential usable as Basic auth (`AWS` and a token).
#[derive(Clone)]
pub struct Token {
    pub username: String,
    pub password: String,
    /// Unix seconds.
    pub expires_at: f64,
}

static CACHE: Mutex<Option<HashMap<(i64, String), Token>>> = Mutex::new(None);

fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// A token for registry `id` (cached by registry and access key).
pub async fn token(id: i64, url: &str, creds: &sigv4::Credentials, endpoint: Option<&str>) -> Result<Token, EcrError> {
    let key = (id, creds.access_key_id.clone());
    if let Some(t) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).get(&key)
        && t.expires_at - MARGIN_SECS > now()
    {
        return Ok(t.clone());
    }
    let region = region_of(url).ok_or(EcrError::Address)?;
    let t = fetch(&region, creds, endpoint).await?;
    CACHE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(key, t.clone());
    Ok(t)
}

/// Forgets cached tokens of a registry (its credentials changed or it was deleted).
pub fn forget(id: i64) {
    if let Some(m) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        m.retain(|(rid, _), _| *rid != id);
    }
}

/// Calls `GetAuthorizationToken` in `region` (`endpoint` overrides the API address).
pub async fn fetch(region: &str, creds: &sigv4::Credentials, endpoint: Option<&str>) -> Result<Token, EcrError> {
    let base = endpoint.map(|e| e.trim_end_matches('/').to_owned()).unwrap_or_else(|| {
        let suffix = if region.starts_with("cn-") { "amazonaws.com.cn" } else { "amazonaws.com" };
        format!("https://api.ecr.{region}.{suffix}")
    });
    let host = base.split_once("://").map_or(base.as_str(), |(_, h)| h).to_owned();
    let body = b"{}".to_vec();
    let payload_hash = sigv4::sha256_hex(&body);
    let date = sigv4::amz_date(now() as i64);
    let target = "AmazonEC2ContainerRegistry_V20150921.GetAuthorizationToken";
    let headers = vec![
        ("content-type".to_owned(), "application/x-amz-json-1.1".to_owned()),
        ("host".to_owned(), host),
        ("x-amz-date".to_owned(), date.clone()),
        ("x-amz-target".to_owned(), target.to_owned()),
    ];
    let req = sigv4::Request { method: "POST", path: "/", query: &[], headers: &headers, payload_hash: &payload_hash };
    let sig = sigv4::sign(&req, creds, region, "ecr", &date);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| EcrError::Transport(e.to_string()))?;
    let res = client
        .post(format!("{base}/"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-date", &date)
        .header("x-amz-target", target)
        .header(reqwest::header::AUTHORIZATION, sig.authorization)
        .body(body)
        .send()
        .await
        .map_err(|e| EcrError::Transport(e.without_url().to_string()))?;
    let status = res.status();
    let text = res.text().await.map_err(|e| EcrError::Transport(e.without_url().to_string()))?;
    let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if !status.is_success() {
        let message = v
            .get("message")
            .or_else(|| v.get("Message"))
            .and_then(Value::as_str)
            .unwrap_or("no message")
            .chars()
            .take(200)
            .collect();
        return Err(EcrError::Refused { status: status.as_u16(), message });
    }
    let data = v.get("authorizationData").and_then(|d| d.get(0)).ok_or(EcrError::Answer("no authorizationData"))?;
    let encoded = data.get("authorizationToken").and_then(Value::as_str).ok_or(EcrError::Answer("no token"))?;
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .ok()
        .and_then(|b| String::from_utf8(b).ok())
        .ok_or(EcrError::Answer("token is not base64"))?;
    let (username, password) = decoded.split_once(':').ok_or(EcrError::Answer("token is not user:password"))?;
    let expires_at = data.get("expiresAt").and_then(Value::as_f64).unwrap_or_else(|| now() + 3600.0);
    Ok(Token { username: username.to_owned(), password: password.to_owned(), expires_at })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regions_from_addresses() {
        assert_eq!(region_of("123456789012.dkr.ecr.eu-west-1.amazonaws.com").as_deref(), Some("eu-west-1"));
        assert_eq!(region_of("https://123456789012.dkr.ecr.us-east-2.amazonaws.com/app").as_deref(), Some("us-east-2"));
        assert_eq!(region_of("1.dkr.ecr.cn-north-1.amazonaws.com.cn").as_deref(), Some("cn-north-1"));
        assert_eq!(region_of("registry.example.com"), None);
        assert_eq!(region_of("ecr.eu-west-1.amazonaws.com"), None);
    }
}
