//! `/api/crane/registries/{id}/...`: browse a stored registry through its v2 API
//! (repositories, tags, manifest details) and delete tags. Administrators only: the
//! stored credentials are the administrator's, and listings are not filtered.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use reqwest::Method;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, LINK, WWW_AUTHENTICATE};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::auth::Auth;
use super::error::{ApiError, ApiResult};
use crate::state::AppState;

const OCI_INDEX: &str = "application/vnd.oci.image.index.v1+json";
const DOCKER_LIST: &str = "application/vnd.docker.distribution.manifest.list.v2+json";
const OCI_MANIFEST: &str = "application/vnd.oci.image.manifest.v1+json";
const DOCKER_MANIFEST: &str = "application/vnd.docker.distribution.manifest.v2+json";
const MANIFESTS: [&str; 4] = [OCI_INDEX, DOCKER_LIST, OCI_MANIFEST, DOCKER_MANIFEST];
/// Pages followed when listing tags.
const TAG_PAGES: usize = 20;

/// A registry API session: follows Basic and Bearer challenges and keeps the token.
struct Session {
    http: reqwest::Client,
    base: String,
    creds: Option<(String, String)>,
    authorization: Option<String>,
}

fn unreachable(e: reqwest::Error) -> ApiError {
    ApiError::new(StatusCode::BAD_GATEWAY, "Unable to reach the registry", e.without_url().to_string())
}

impl Session {
    /// Uses the registry's management configuration when one is set
    /// (`POST /api/registries/{id}/configure`), else its pull credentials.
    async fn open(state: &AppState, id: i64) -> ApiResult<Self> {
        let r = state.store().registry(id).await?;
        let mut base = super::registries::api_base(&r.url);
        let mut http = None;
        let creds = match super::registries::management(state, id).await? {
            Some(m) => {
                http = Some(m.client()?);
                if m.tls && base.starts_with("http://") {
                    base = base.replacen("http://", "https://", 1);
                }
                match m.credentials {
                    Some((user, pass)) if r.kind == crane_compat::registries::registry_type::ECR => {
                        let keys = crate::sigv4::Credentials { access_key_id: user, secret_access_key: pass };
                        let t = crate::ecr::token(id, &r.url, &keys, state.config().ecr_endpoint.as_deref())
                            .await
                            .map_err(ApiError::internal)?;
                        Some((t.username, t.password))
                    }
                    other => other,
                }
            }
            None => state.registry_auth(&r).await.map_err(ApiError::internal)?.map(|a| (a.username, a.password)),
        };
        let http = match http {
            Some(h) => h,
            None => reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(30))
                .build()
                .map_err(ApiError::internal)?,
        };
        Ok(Self { http, base, creds, authorization: None })
    }

    fn request(&self, method: &Method, path: &str, accept: &[&str]) -> reqwest::RequestBuilder {
        let mut b = self.http.request(method.clone(), format!("{}{path}", self.base));
        for a in accept {
            b = b.header(ACCEPT, *a);
        }
        if let Some(h) = &self.authorization {
            b = b.header(AUTHORIZATION, h);
        }
        b
    }

    /// Sends a request, answering one authentication challenge.
    async fn send(&mut self, method: Method, path: &str, accept: &[&str]) -> ApiResult<reqwest::Response> {
        let res = self.request(&method, path, accept).send().await.map_err(unreachable)?;
        if res.status() != StatusCode::UNAUTHORIZED {
            return Ok(res);
        }
        let challenge = res.headers().get(WWW_AUTHENTICATE).and_then(|h| h.to_str().ok()).unwrap_or_default();
        self.authorization = Some(self.answer(challenge).await?);
        self.request(&method, path, accept).send().await.map_err(unreachable)
    }

    async fn answer(&self, challenge: &str) -> ApiResult<String> {
        let denied = || ApiError::bad_request("The registry refused the credentials");
        if !challenge.to_ascii_lowercase().starts_with("bearer") {
            let (user, pass) =
                self.creds.as_ref().ok_or_else(|| ApiError::bad_request("The registry needs authentication"))?;
            return Ok(format!("Basic {}", base64_basic(user, pass)));
        }
        let p = super::registries::challenge_params(challenge);
        let realm = p.get("realm").ok_or_else(|| ApiError::bad_request("Invalid authentication challenge"))?;
        if !realm.starts_with("https://") && !realm.starts_with("http://") {
            return Err(ApiError::bad_request("Invalid authentication challenge"));
        }
        let mut q = Vec::new();
        for k in ["service", "scope"] {
            if let Some(v) = p.get(k) {
                q.push((k, v.clone()));
            }
        }
        let mut req = self.http.get(realm).query(&q);
        if let Some((user, pass)) = &self.creds {
            req = req.query(&[("account", user)]).basic_auth(user, Some(pass));
        }
        let res = req.send().await.map_err(unreachable)?;
        if !res.status().is_success() {
            return Err(denied());
        }
        let body: Value = res.json().await.map_err(unreachable)?;
        let token = body.get("token").or_else(|| body.get("access_token")).and_then(Value::as_str).unwrap_or_default();
        if token.is_empty() {
            return Err(denied());
        }
        Ok(format!("Bearer {token}"))
    }
}

fn base64_basic(user: &str, pass: &str) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pass}"))
}

/// Maps a registry error status to ours.
fn status_error(status: reqwest::StatusCode, what: &str) -> ApiError {
    match status.as_u16() {
        404 => ApiError::not_found(format!("No such {what} in the registry")),
        401 | 403 => {
            ApiError::new(StatusCode::FORBIDDEN, "The registry refused this request", format!("HTTP {status}"))
        }
        405 => {
            ApiError::new(StatusCode::CONFLICT, "The registry does not allow this operation", format!("HTTP {status}"))
        }
        _ => ApiError::new(StatusCode::BAD_GATEWAY, "The registry request failed", format!("HTTP {status}")),
    }
}

/// `name` of the distribution spec: lowercase components separated by `/`.
fn valid_repository(r: &str) -> bool {
    !r.is_empty()
        && r.len() <= 255
        && r.split('/').all(|c| {
            !c.is_empty()
                && c.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-'))
                && c.as_bytes()[0].is_ascii_alphanumeric()
                && c.as_bytes()[c.len() - 1].is_ascii_alphanumeric()
        })
}

fn valid_digest(r: &str) -> bool {
    r.strip_prefix("sha256:").is_some_and(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// A tag or a digest.
fn valid_reference(r: &str) -> bool {
    valid_digest(r)
        || (!r.is_empty()
            && r.len() <= 128
            && r.as_bytes()[0] != b'.'
            && r.as_bytes()[0] != b'-'
            && r.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-')))
}

/// The `last` parameter of a `Link: <...?last=x&n=y>; rel="next"` header.
fn next_last(link: Option<&str>) -> Option<String> {
    let link = link?;
    if !link.contains("rel=\"next\"") {
        return None;
    }
    let target = link.split_once('<')?.1.split_once('>')?.0;
    let query = target.split_once('?')?.1;
    url::form_urlencoded::parse(query.as_bytes()).find(|(k, _)| k == "last").map(|(_, v)| v.into_owned())
}

#[derive(Debug, Deserialize)]
pub struct CatalogQuery {
    #[serde(default)]
    last: Option<String>,
    #[serde(default)]
    n: Option<u32>,
}

#[derive(Debug, Serialize)]
pub struct Catalog {
    repositories: Vec<String>,
    /// Pass back as `last` for the next page; absent on the last page.
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<String>,
}

/// `GET /api/crane/registries/{id}/catalog?last=&n=`: one page of repositories.
pub async fn catalog(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    Query(q): Query<CatalogQuery>,
) -> ApiResult<Json<Catalog>> {
    auth.require_admin()?;
    let n = q.n.unwrap_or(100).clamp(1, 1000);
    let mut path = format!("/v2/_catalog?n={n}");
    if let Some(last) = q.last.as_deref().filter(|l| !l.is_empty()) {
        if !valid_repository(last) {
            return Err(ApiError::bad_request("Invalid repository name"));
        }
        path.push_str(&format!("&last={last}"));
    }
    let mut s = Session::open(&state, id).await?;
    let res = s.send(Method::GET, &path, &["application/json"]).await?;
    if !res.status().is_success() {
        // Docker Hub and others do not list repositories.
        if matches!(res.status().as_u16(), 401 | 403 | 404) {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "This registry does not list its repositories",
                "Open a repository by name instead",
            ));
        }
        return Err(status_error(res.status(), "catalog"));
    }
    let next = next_last(res.headers().get(LINK).and_then(|h| h.to_str().ok()));
    let body: Value = res.json().await.map_err(unreachable)?;
    let repositories = strings(body.get("repositories"));
    Ok(Json(Catalog { repositories, next }))
}

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|t| t.as_str().map(str::to_owned)).collect())
        .unwrap_or_default()
}

#[derive(Debug, Deserialize)]
pub struct RepoQuery {
    repository: String,
}

#[derive(Debug, Serialize)]
pub struct Tags {
    repository: String,
    tags: Vec<String>,
    /// More tags than the pages followed.
    truncated: bool,
}

/// `GET /api/crane/registries/{id}/tags?repository=`.
pub async fn tags(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    Query(q): Query<RepoQuery>,
) -> ApiResult<Json<Tags>> {
    auth.require_admin()?;
    if !valid_repository(&q.repository) {
        return Err(ApiError::bad_request("Invalid repository name"));
    }
    let mut s = Session::open(&state, id).await?;
    let mut tags = Vec::new();
    let mut last: Option<String> = None;
    for _ in 0..TAG_PAGES {
        let mut path = format!("/v2/{}/tags/list?n=1000", q.repository);
        if let Some(l) = &last {
            path.push_str(&format!("&last={}", url::form_urlencoded::byte_serialize(l.as_bytes()).collect::<String>()));
        }
        let res = s.send(Method::GET, &path, &["application/json"]).await?;
        if !res.status().is_success() {
            return Err(status_error(res.status(), "repository"));
        }
        last = next_last(res.headers().get(LINK).and_then(|h| h.to_str().ok()));
        let body: Value = res.json().await.map_err(unreachable)?;
        tags.extend(strings(body.get("tags")));
        if last.is_none() {
            break;
        }
    }
    Ok(Json(Tags { repository: q.repository, tags, truncated: last.is_some() }))
}

#[derive(Debug, Deserialize)]
pub struct ManifestQuery {
    repository: String,
    reference: String,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Platform {
    os: String,
    architecture: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    variant: String,
    digest: String,
    size: u64,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestView {
    digest: String,
    media_type: String,
    /// `index` (several platforms) or `image`.
    kind: &'static str,
    size: u64,
    platforms: Vec<Platform>,
    #[serde(skip_serializing_if = "Option::is_none")]
    created: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    os: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    architecture: String,
    layers: usize,
    layers_size: u64,
}

fn query_ok(q: &ManifestQuery) -> ApiResult<()> {
    if !valid_repository(&q.repository) {
        return Err(ApiError::bad_request("Invalid repository name"));
    }
    if !valid_reference(&q.reference) {
        return Err(ApiError::bad_request("Invalid tag or digest"));
    }
    Ok(())
}

/// `GET /api/crane/registries/{id}/manifest?repository=&reference=`: digest, platforms
/// (for an index) or created date, platform and layers (for an image).
pub async fn manifest(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    Query(q): Query<ManifestQuery>,
) -> ApiResult<Json<ManifestView>> {
    auth.require_admin()?;
    query_ok(&q)?;
    let mut s = Session::open(&state, id).await?;
    let res = s.send(Method::GET, &format!("/v2/{}/manifests/{}", q.repository, q.reference), &MANIFESTS).await?;
    if !res.status().is_success() {
        return Err(status_error(res.status(), "tag"));
    }
    let header = |n: &str| res.headers().get(n).and_then(|h| h.to_str().ok()).map(str::to_owned);
    let digest_header = header("docker-content-digest");
    let content_type = header(CONTENT_TYPE.as_str()).unwrap_or_default();
    let bytes = res.bytes().await.map_err(unreachable)?;
    let digest = digest_header
        .filter(|d| valid_digest(d))
        .unwrap_or_else(|| format!("sha256:{}", hex::encode(Sha256::digest(&bytes))));
    let doc: Value = serde_json::from_slice(&bytes)
        .map_err(|_| ApiError::new(StatusCode::BAD_GATEWAY, "The registry sent an invalid manifest", ""))?;
    let media_type = doc.get("mediaType").and_then(Value::as_str).map(str::to_owned).unwrap_or(content_type);
    let mut view = ManifestView { digest, size: bytes.len() as u64, ..Default::default() };
    if let Some(list) = doc.get("manifests").and_then(Value::as_array) {
        view.kind = "index";
        view.platforms = list
            .iter()
            .filter_map(|m| {
                let p = m.get("platform")?;
                let str_of = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
                let os = str_of(p, "os");
                // Attestation manifests carry `unknown/unknown`.
                (os != "unknown").then(|| Platform {
                    os,
                    architecture: str_of(p, "architecture"),
                    variant: str_of(p, "variant"),
                    digest: str_of(m, "digest"),
                    size: m.get("size").and_then(Value::as_u64).unwrap_or(0),
                })
            })
            .collect();
    } else {
        view.kind = "image";
        let layers = doc.get("layers").and_then(Value::as_array).cloned().unwrap_or_default();
        view.layers = layers.len();
        view.layers_size = layers.iter().filter_map(|l| l.get("size").and_then(Value::as_u64)).sum();
        let config = doc.get("config").and_then(|c| c.get("digest")).and_then(Value::as_str).unwrap_or_default();
        if valid_digest(config) {
            let res = s.send(Method::GET, &format!("/v2/{}/blobs/{config}", q.repository), &["*/*"]).await?;
            if res.status().is_success()
                && let Ok(cfg) = res.json::<Value>().await
            {
                let get = |k: &str| cfg.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
                view.created = Some(get("created")).filter(|c| !c.is_empty());
                view.os = get("os");
                view.architecture = get("architecture");
            }
        }
    }
    view.media_type = media_type;
    Ok(Json(view))
}

/// `DELETE /api/crane/registries/{id}/manifest?repository=&reference=`: deletes the
/// manifest a tag points to (every tag sharing that digest goes with it). 409 when the
/// registry does not allow deletes.
pub async fn delete_manifest(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    Query(q): Query<ManifestQuery>,
) -> ApiResult<StatusCode> {
    auth.require_admin()?;
    query_ok(&q)?;
    let mut s = Session::open(&state, id).await?;
    let digest = if valid_digest(&q.reference) {
        q.reference.clone()
    } else {
        let res = s.send(Method::HEAD, &format!("/v2/{}/manifests/{}", q.repository, q.reference), &MANIFESTS).await?;
        if !res.status().is_success() {
            return Err(status_error(res.status(), "tag"));
        }
        res.headers()
            .get("docker-content-digest")
            .and_then(|h| h.to_str().ok())
            .filter(|d| valid_digest(d))
            .map(str::to_owned)
            .ok_or_else(|| ApiError::new(StatusCode::BAD_GATEWAY, "The registry did not report the digest", ""))?
    };
    let res = s.send(Method::DELETE, &format!("/v2/{}/manifests/{digest}", q.repository), &[]).await?;
    if !res.status().is_success() {
        return Err(status_error(res.status(), "tag"));
    }
    tracing::info!(registry = id, repository = %q.repository, %digest, user = %auth.user.username, "registry manifest deleted");
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_references_and_links() {
        assert!(valid_repository("library/alpine"));
        assert!(valid_repository("a/b-c/d.e_f"));
        assert!(!valid_repository("Alpine"));
        assert!(!valid_repository("a//b"));
        assert!(!valid_repository("../etc"));
        assert!(!valid_repository("a/b?x=1"));
        assert!(valid_reference("v1.2.3"));
        assert!(valid_reference(&format!("sha256:{}", "a".repeat(64))));
        assert!(!valid_reference("-x"));
        assert!(!valid_reference("a/b"));
        assert!(!valid_reference("sha256:zz"));
        assert_eq!(next_last(Some("</v2/_catalog?last=b%2Fc&n=2>; rel=\"next\"")).as_deref(), Some("b/c"));
        assert_eq!(next_last(Some("</v2/_catalog?last=b&n=2>; rel=\"prev\"")), None);
        assert_eq!(next_last(None), None);
    }
}
