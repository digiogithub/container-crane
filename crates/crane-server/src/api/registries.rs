//! `/api/registries`: stored registry credentials, used for engine pulls and compose.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use crane_compat::registries::{Registry, RegistryPayload, registry_type};
use crane_core::model::Environment;
use crane_core::rbac::Permission;
use crane_store::{NewRegistry, RegistryRecord};

use super::auth::Auth;
use super::error::{ApiError, ApiResult, parse_body};
use crate::state::AppState;

fn dto(r: &RegistryRecord) -> Registry {
    Registry {
        id: r.id,
        kind: r.kind,
        name: r.name.clone(),
        url: r.url.clone(),
        base_url: r.base_url.clone(),
        authentication: r.password_secret.is_some(),
        username: r.username.clone(),
        registry_accesses: Default::default(),
    }
}

/// `GET /api/registries` (any authenticated user; no secrets).
pub async fn list(State(state): State<AppState>, auth: Auth) -> ApiResult<Json<Vec<Registry>>> {
    let access = accesses_view(&state, &auth).await?;
    Ok(Json(state.store().registries().await?.iter().map(|r| with_access(dto(r), &access)).collect()))
}

/// `GET /api/registries/{id}`.
pub async fn get(State(state): State<AppState>, _auth: Auth, Path(id): Path<i64>) -> ApiResult<Json<Registry>> {
    Ok(Json(dto(&state.store().registry(id).await?)))
}

/// Merges a payload over `current` (or defaults) and stores the password secret.
async fn build(
    state: &AppState,
    p: RegistryPayload,
    current: Option<&RegistryRecord>,
) -> ApiResult<(NewRegistry, Option<i64>)> {
    let kind = p.kind.or(current.map(|c| c.kind)).unwrap_or(registry_type::CUSTOM);
    if !(1..=8).contains(&kind) {
        return Err(ApiError::bad_request("Invalid registry type"));
    }
    let name = p.name.or(current.map(|c| c.name.clone())).unwrap_or_default().trim().to_owned();
    if name.is_empty() {
        return Err(ApiError::bad_request("Name is required"));
    }
    let mut url = p.url.or(current.map(|c| c.url.clone())).unwrap_or_default().trim().to_owned();
    if url.is_empty() {
        url = match kind {
            registry_type::DOCKER_HUB => "docker.io".into(),
            registry_type::GITHUB => "ghcr.io".into(),
            registry_type::QUAY => "quay.io".into(),
            _ => return Err(ApiError::bad_request("URL is required")),
        };
    }
    if url.chars().any(char::is_whitespace) {
        return Err(ApiError::bad_request("Invalid URL"));
    }
    let auth = p.authentication.unwrap_or_else(|| {
        p.password.as_deref().is_some_and(|s| !s.is_empty()) || current.is_some_and(|c| c.password_secret.is_some())
    });
    let username =
        if auth { p.username.or(current.map(|c| c.username.clone())).unwrap_or_default() } else { String::new() };
    let old_secret = current.and_then(|c| c.password_secret);
    let (secret, obsolete) = match (auth, p.password.filter(|s| !s.is_empty())) {
        (false, _) => (None, old_secret),
        (true, Some(pw)) => {
            let ct = state.secrets().encrypt(pw.as_bytes()).map_err(ApiError::internal)?;
            (Some(state.store().put_secret("registry_password", &ct).await?), old_secret)
        }
        (true, None) if old_secret.is_some() => (old_secret, None),
        (true, None) => return Err(ApiError::bad_request("Password is required when authentication is enabled")),
    };
    let base_url = p.baseurl.or(current.map(|c| c.base_url.clone())).unwrap_or_default();
    Ok((NewRegistry { id: None, name, kind, url, base_url, username, password_secret: secret }, obsolete))
}

/// `POST /api/registries` (admin).
pub async fn create(State(state): State<AppState>, auth: Auth, body: Bytes) -> ApiResult<Json<Registry>> {
    auth.require_admin()?;
    let (new, _) = build(&state, parse_body(&body)?, None).await?;
    let secret = new.password_secret;
    match state.store().create_registry(new).await {
        Ok(r) => Ok(Json(dto(&r))),
        Err(e) => {
            if let Some(s) = secret {
                state.store().delete_secret(s).await?;
            }
            Err(e.into())
        }
    }
}

/// `PUT /api/registries/{id}` (admin).
pub async fn update(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<Json<Registry>> {
    auth.require_admin()?;
    let current = state.store().registry(id).await?;
    let (new, obsolete) = build(&state, parse_body(&body)?, Some(&current)).await?;
    let r = state.store().update_registry(id, new).await?;
    crate::ecr::forget(id);
    if let Some(s) = obsolete {
        state.store().delete_secret(s).await?;
    }
    Ok(Json(dto(&r)))
}

/// `DELETE /api/registries/{id}` (admin).
pub async fn delete(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    auth.require_admin()?;
    let current = state.store().registry(id).await?;
    let management = state.store().registry_management(id).await?;
    state.store().delete_registry(id).await?;
    crate::ecr::forget(id);
    for s in current.password_secret.into_iter().chain(management) {
        state.store().delete_secret(s).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// How the registry is browsed (`POST /api/registries/{id}/configure`), stored encrypted.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Management {
    /// `None`: browse anonymously.
    pub credentials: Option<(String, String)>,
    pub region: String,
    pub tls: bool,
    pub tls_skip_verify: bool,
    pub ca_pem: Vec<u8>,
    pub cert_pem: Vec<u8>,
    pub key_pem: Vec<u8>,
}

impl Management {
    /// An HTTP client with these TLS settings; a malformed PEM file is a 400.
    pub fn client(&self) -> ApiResult<reqwest::Client> {
        let mut b = reqwest::Client::builder().timeout(std::time::Duration::from_secs(30));
        if self.tls_skip_verify {
            b = b.danger_accept_invalid_certs(true);
        }
        if !self.ca_pem.is_empty() {
            pem_blocks(&self.ca_pem, "CERTIFICATE", "The TLS CA certificate")?;
            let ca = reqwest::Certificate::from_pem(&self.ca_pem)
                .map_err(|_| ApiError::bad_request("The TLS CA certificate is not valid PEM"))?;
            b = b.add_root_certificate(ca);
        }
        if !self.cert_pem.is_empty() {
            pem_blocks(&self.cert_pem, "CERTIFICATE", "The TLS client certificate")?;
            pem_blocks(&self.key_pem, "PRIVATE KEY", "The TLS client key")?;
            let pem = [self.cert_pem.as_slice(), b"\n", self.key_pem.as_slice()].concat();
            let id = reqwest::Identity::from_pem(&pem)
                .map_err(|_| ApiError::bad_request("The TLS client certificate or key is not valid PEM"))?;
            b = b.identity(id);
        }
        b.build().map_err(|e| ApiError::bad_request(format!("Invalid TLS configuration: {e}")))
    }
}

/// Checks `pem` holds at least one complete, base64-decodable block whose label ends
/// with `label` (`CERTIFICATE`, `PRIVATE KEY` also matching `RSA PRIVATE KEY`, ...).
fn pem_blocks(pem: &[u8], label: &str, what: &str) -> ApiResult<()> {
    use base64::Engine as _;
    let bad = || ApiError::bad_request(format!("{what} is not valid PEM"));
    let text = std::str::from_utf8(pem).map_err(|_| bad())?;
    let mut found = false;
    let mut rest = text;
    while let Some(start) = rest.find("-----BEGIN ") {
        let after = &rest[start + 11..];
        let head_end = after.find("-----").ok_or_else(bad)?;
        let name = &after[..head_end];
        let body_and_rest = &after[head_end + 5..];
        let end_marker = format!("-----END {name}-----");
        let end = body_and_rest.find(&end_marker).ok_or_else(bad)?;
        let body: String = body_and_rest[..end].split_whitespace().collect();
        base64::engine::general_purpose::STANDARD.decode(&body).map_err(|_| bad())?;
        if body.is_empty() {
            return Err(bad());
        }
        found |= name.ends_with(label);
        rest = &body_and_rest[end + end_marker.len()..];
    }
    if found { Ok(()) } else { Err(bad()) }
}

/// The registry's management configuration, if one was set.
pub async fn management(state: &AppState, id: i64) -> ApiResult<Option<Management>> {
    let Some(sid) = state.store().registry_management(id).await? else { return Ok(None) };
    let plain = state.secrets().decrypt(&state.store().secret(sid).await?).map_err(ApiError::internal)?;
    Ok(Some(serde_json::from_slice(&plain).map_err(ApiError::internal)?))
}

/// `POST /api/registries/{id}/configure` (admin): credentials and TLS settings used to
/// browse the registry, independent of the ones used to pull. 204.
pub async fn configure(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: axum::body::Bytes,
) -> ApiResult<StatusCode> {
    auth.require_admin()?;
    state.store().registry(id).await?;
    let p: crane_compat::registries::RegistryConfigurePayload =
        crane_compat::input::parse(&body).map_err(|e| ApiError::bad_request(e.to_string()))?;
    if p.authentication && (p.username.trim().is_empty() || p.password.is_empty()) {
        return Err(ApiError::bad_request("Username and password are required with authentication"));
    }
    if p.tlscertfile.is_empty() != p.tlskeyfile.is_empty() {
        return Err(ApiError::bad_request("A TLS client certificate needs its key, and the other way round"));
    }
    let m = Management {
        credentials: p.authentication.then(|| (p.username.trim().to_owned(), p.password)),
        region: p.region.trim().to_owned(),
        tls: p.tls,
        tls_skip_verify: p.tlsskipverify,
        ca_pem: p.tlscacertfile,
        cert_pem: p.tlscertfile,
        key_pem: p.tlskeyfile,
    };
    m.client()?;
    let plain = serde_json::to_vec(&m).map_err(ApiError::internal)?;
    let ct = state.secrets().encrypt(&plain).map_err(ApiError::internal)?;
    let sid = state.store().put_secret("registry_management", &ct).await?;
    if let Some(old) = state.store().set_registry_management(id, Some(sid)).await? {
        state.store().delete_secret(old).await?;
    }
    tracing::info!(registry = id, auth = m.credentials.is_some(), tls = m.tls, "registry management configured");
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, serde::Deserialize)]
struct PingPayload {
    #[serde(default)]
    id: Option<i64>,
    #[serde(default, rename = "type")]
    kind: Option<i64>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    authentication: Option<bool>,
    #[serde(default)]
    username: Option<String>,
    #[serde(default)]
    password: Option<String>,
    #[serde(default)]
    tlsskipverify: bool,
}

/// The registry API base for a registry host (`docker.io` lives elsewhere).
pub(crate) fn api_base(url: &str) -> String {
    let url = url.trim().trim_end_matches('/');
    let (scheme, host) = match url.split_once("://") {
        Some((s, h)) => (s, h),
        None => ("https", url),
    };
    let host = host.split('/').next().unwrap_or_default();
    let host = if matches!(host, "docker.io" | "index.docker.io") { "registry-1.docker.io" } else { host };
    format!("{scheme}://{host}")
}

/// `key="value"` parameters of a `WWW-Authenticate` challenge.
pub(crate) fn challenge_params(h: &str) -> std::collections::BTreeMap<String, String> {
    let mut out = std::collections::BTreeMap::new();
    let rest = h.split_once(' ').map(|(_, r)| r).unwrap_or_default();
    let mut s = rest;
    while let Some((k, v)) = s.split_once('=') {
        let k = k.trim().trim_start_matches(',').trim().to_ascii_lowercase();
        let v = v.trim_start();
        let (val, next) = if let Some(q) = v.strip_prefix('"') {
            match q.split_once('"') {
                Some((val, next)) => (val, next),
                None => (q, ""),
            }
        } else {
            v.split_once(',').unwrap_or((v, ""))
        };
        out.insert(k, val.to_owned());
        s = next.trim_start_matches(',');
    }
    out
}

/// Checks the registry answers its API (`/v2/`) with the given credentials, following
/// Basic or Bearer token challenges.
async fn ping_registry(http: &reqwest::Client, url: &str, creds: Option<(&str, &str)>) -> ApiResult<()> {
    let unreachable =
        |e: reqwest::Error| ApiError::new(StatusCode::BAD_GATEWAY, "Unable to reach the registry", e.to_string());
    let denied = || ApiError::bad_request("The registry refused the credentials");
    let v2 = format!("{}/v2/", api_base(url));
    let res = http.get(&v2).send().await.map_err(unreachable)?;
    if res.status().is_success() {
        return Ok(());
    }
    if res.status() != StatusCode::UNAUTHORIZED {
        return Err(ApiError::bad_request(format!("Not a registry API (HTTP {} on /v2/)", res.status().as_u16())));
    }
    let challenge = res.headers().get("www-authenticate").and_then(|h| h.to_str().ok()).unwrap_or_default().to_owned();
    let Some((user, pass)) = creds else {
        return Err(ApiError::bad_request("The registry needs authentication"));
    };
    let authed = if challenge.to_ascii_lowercase().starts_with("bearer") {
        let p = challenge_params(&challenge);
        let realm = p.get("realm").ok_or_else(|| ApiError::bad_request("Invalid authentication challenge"))?;
        if !realm.starts_with("https://") && !realm.starts_with("http://") {
            return Err(ApiError::bad_request("Invalid authentication challenge"));
        }
        let mut q = vec![("account", user.to_owned())];
        if let Some(s) = p.get("service") {
            q.push(("service", s.clone()));
        }
        let res = http.get(realm).query(&q).basic_auth(user, Some(pass)).send().await.map_err(unreachable)?;
        if !res.status().is_success() {
            return Err(denied());
        }
        let body: serde_json::Value = res.json().await.map_err(unreachable)?;
        let token = body.get("token").or_else(|| body.get("access_token")).and_then(|t| t.as_str()).unwrap_or_default();
        http.get(&v2).bearer_auth(token).send().await.map_err(unreachable)?
    } else {
        http.get(&v2).basic_auth(user, Some(pass)).send().await.map_err(unreachable)?
    };
    if authed.status().is_success() { Ok(()) } else { Err(denied()) }
}

/// `POST /api/registries/ping` (admin): checks a registry's address and credentials.
/// `Id` reuses a stored registry's password when none is given. 204 when it answers.
pub async fn ping(State(state): State<AppState>, auth: Auth, body: Bytes) -> ApiResult<StatusCode> {
    auth.require_admin()?;
    let p: PingPayload = parse_body(&body)?;
    let current = match p.id {
        Some(id) => Some(state.store().registry(id).await?),
        None => None,
    };
    let mut url = p.url.or(current.as_ref().map(|c| c.url.clone())).unwrap_or_default();
    if url.trim().is_empty() {
        url = match p.kind.or(current.as_ref().map(|c| c.kind)) {
            Some(registry_type::DOCKER_HUB) => "docker.io".into(),
            Some(registry_type::GITHUB) => "ghcr.io".into(),
            Some(registry_type::QUAY) => "quay.io".into(),
            _ => return Err(ApiError::bad_request("URL is required")),
        };
    }
    if url.chars().any(char::is_whitespace) {
        return Err(ApiError::bad_request("Invalid URL"));
    }
    let use_auth = p.authentication.unwrap_or_else(|| {
        p.password.as_deref().is_some_and(|s| !s.is_empty())
            || current.as_ref().is_some_and(|c| c.password_secret.is_some())
    });
    let username = p.username.or(current.as_ref().map(|c| c.username.clone())).unwrap_or_default();
    let password = match (p.password.filter(|s| !s.is_empty()), current.as_ref().and_then(|c| c.password_secret)) {
        (Some(pw), _) => pw,
        (None, Some(sid)) if use_auth => {
            let ct = state.store().secret(sid).await?;
            String::from_utf8(state.secrets().decrypt(&ct).map_err(ApiError::internal)?).map_err(ApiError::internal)?
        }
        _ => String::new(),
    };
    let http = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .danger_accept_invalid_certs(p.tlsskipverify)
        .build()
        .map_err(ApiError::internal)?;
    let kind = p.kind.or(current.as_ref().map(|c| c.kind));
    let (username, password) = if use_auth && kind == Some(registry_type::ECR) {
        let creds = crate::sigv4::Credentials { access_key_id: username, secret_access_key: password };
        let region = crate::ecr::region_of(&url)
            .ok_or_else(|| ApiError::bad_request(crate::ecr::EcrError::Address.to_string()))?;
        let t = crate::ecr::fetch(&region, &creds, state.config().ecr_endpoint.as_deref())
            .await
            .map_err(|e| ApiError::bad_request(e.to_string()))?;
        (t.username, t.password)
    } else {
        (username, password)
    };
    let creds = use_auth.then_some((username.as_str(), password.as_str()));
    ping_registry(&http, &url, creds).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// On whose behalf registry credentials are used.
pub enum RegistryUser<'a> {
    /// The server itself (service webhooks): every registry.
    System,
    /// A user: registries they may use on the environment.
    User(&'a Auth),
    /// Nobody in particular (a stack whose deployer is gone): unrestricted registries only.
    Nobody,
}

/// Registries usable on `env`: a registry with access rows for the environment is
/// limited to the users and teams listed there (administrators and environment
/// administrators always pass); one without rows is usable by anyone holding
/// `RegistryUse` (ADR 0007).
pub async fn usable(state: &AppState, env: &Environment, who: RegistryUser<'_>) -> ApiResult<Vec<RegistryRecord>> {
    let all = state.store().registries().await?;
    let viewer = match who {
        RegistryUser::System => return Ok(all),
        RegistryUser::User(auth) => {
            let acc = super::environments::access(state, auth, env).await?;
            if acc.admin || acc.allows(Permission::EnvironmentManage) {
                return Ok(all);
            }
            if !acc.allows(Permission::RegistryUse) {
                return Ok(vec![]);
            }
            Some(auth)
        }
        RegistryUser::Nobody => None,
    };
    let rows: Vec<_> =
        state.store().registry_accesses().await?.into_iter().filter(|a| a.environment_id == env.id).collect();
    Ok(all
        .into_iter()
        .filter(|r| match rows.iter().find(|a| a.registry_id == r.id) {
            None => true,
            Some(a) => viewer.is_some_and(|v| a.allows(v.user.id, &v.principal.teams)),
        })
        .collect())
}

/// Credentials of the usable registries.
pub async fn auths_for(
    state: &AppState,
    env: &Environment,
    who: RegistryUser<'_>,
) -> ApiResult<Vec<crane_docker::registry::RegistryAuth>> {
    let mut out = Vec::new();
    for r in usable(state, env, who).await? {
        match state.registry_auth(&r).await {
            Ok(a) => out.extend(a),
            Err(e) => tracing::warn!(registry = r.id, error = %e, "registry credentials unavailable"),
        }
    }
    Ok(out)
}

/// For `POST /images/create`: the `X-Registry-Auth` to send. An upstream-style
/// `{"registryId": N}` reference is resolved to registry N's credentials (if usable);
/// with no header, credentials are picked by the image's registry host among the usable
/// registries. Other headers pass unchanged.
pub async fn pull_auth(
    state: &AppState,
    env: &Environment,
    who: RegistryUser<'_>,
    image: &str,
    header: Option<&str>,
) -> ApiResult<Option<String>> {
    use crane_docker::registry::{find_for_image, registry_id_reference, x_registry_auth};
    match header.map(|h| (h, registry_id_reference(h))) {
        Some((_, Some(0))) => Ok(None),
        Some((_, Some(id))) => {
            let r = usable(state, env, who)
                .await?
                .into_iter()
                .find(|r| r.id == id)
                .ok_or_else(|| ApiError::forbidden("This registry is not available to you on this environment"))?;
            Ok(state.registry_auth(&r).await.map_err(ApiError::internal)?.map(|a| x_registry_auth(&a)))
        }
        Some((h, None)) => Ok(Some(h.to_owned())),
        None => {
            let auths = auths_for(state, env, who).await?;
            Ok(find_for_image(&auths, image).map(x_registry_auth))
        }
    }
}

#[derive(Debug, Default, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
struct AccessUpdate {
    #[serde(default)]
    useraccesspolicies: std::collections::BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    teamaccesspolicies: std::collections::BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    namespaces: Vec<String>,
    /// container-crane: lift the restriction (usable by everyone with registry use).
    #[serde(default)]
    unrestricted: bool,
}

/// `GET /api/endpoints/{id}/registries`: registries the caller may use there.
pub async fn for_environment(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> ApiResult<Json<Vec<Registry>>> {
    let env = state.store().environment(id).await?;
    if !super::environments::access(&state, &auth, &env).await?.has_any() {
        return Err(ApiError::forbidden("No access to this environment"));
    }
    let access = accesses_view(&state, &auth).await?;
    Ok(Json(
        usable(&state, &env, RegistryUser::User(&auth)).await?.iter().map(|r| with_access(dto(r), &access)).collect(),
    ))
}

/// `GET /api/endpoints/{id}/dockerhub/{registryId}`: Docker Hub pull limits
/// `{limit, remaining}` for a Docker Hub registry usable on the environment (`0`:
/// anonymous pulls), read from the rate-limit headers Docker Hub returns. Both are 0
/// when Docker Hub sends none (accounts without a limit). Asked from this server, so
/// for edge and agent environments the limit is the server's, not the remote host's.
pub async fn dockerhub_limits(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, registry)): Path<(i64, i64)>,
) -> ApiResult<Json<serde_json::Value>> {
    let env = state.store().environment(id).await?;
    if !super::environments::access(&state, &auth, &env).await?.has_any() {
        return Err(ApiError::forbidden("No access to this environment"));
    }
    let creds = if registry == 0 {
        None
    } else {
        let r = usable(&state, &env, RegistryUser::User(&auth))
            .await?
            .into_iter()
            .find(|r| r.id == registry)
            .ok_or_else(|| ApiError::not_found("Registry not found"))?;
        if r.kind != crane_compat::registries::registry_type::DOCKER_HUB {
            return Err(ApiError::bad_request("Not a Docker Hub registry"));
        }
        state.registry_auth(&r).await.map_err(ApiError::internal)?.map(|a| (a.username, a.password))
    };
    let custom = state.config().dockerhub_endpoint.clone();
    let auth_base = custom.clone().unwrap_or_else(|| "https://auth.docker.io".into());
    let registry_base = custom.unwrap_or_else(|| "https://registry-1.docker.io".into());
    let http =
        reqwest::Client::builder().timeout(std::time::Duration::from_secs(15)).build().map_err(ApiError::internal)?;
    let unreachable = |e: reqwest::Error| {
        ApiError::new(StatusCode::BAD_GATEWAY, "Unable to reach Docker Hub", e.without_url().to_string())
    };
    // The probe image Docker Hub documents for reading the limits; a HEAD does not count.
    const PROBE: &str = "ratelimitpreview/test";
    let mut req = http
        .get(format!("{auth_base}/token"))
        .query(&[("service", "registry.docker.io"), ("scope", &format!("repository:{PROBE}:pull"))]);
    if let Some((user, pass)) = &creds {
        req = req.basic_auth(user, Some(pass));
    }
    let res = req.send().await.map_err(unreachable)?;
    if !res.status().is_success() {
        return Err(ApiError::bad_request("Docker Hub refused the registry credentials"));
    }
    let token: serde_json::Value = res.json().await.map_err(unreachable)?;
    let token = token["token"].as_str().or(token["access_token"].as_str()).unwrap_or_default().to_owned();
    let res = http
        .head(format!("{registry_base}/v2/{PROBE}/manifests/latest"))
        .bearer_auth(token)
        .send()
        .await
        .map_err(unreachable)?;
    let header = |name: &str| -> i64 {
        res.headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(';').next())
            .and_then(|n| n.trim().parse().ok())
            .unwrap_or(0)
    };
    Ok(Json(serde_json::json!({"limit": header("ratelimit-limit"), "remaining": header("ratelimit-remaining")})))
}

/// `PUT /api/endpoints/{id}/registries/{registryId}` (admin): who may use the registry
/// on that environment (empty policies: administrators only, as the reference does);
/// `{"Unrestricted": true}` makes it usable by everyone allowed to use registries.
pub async fn set_access(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, registry)): Path<(i64, i64)>,
    body: Bytes,
) -> ApiResult<StatusCode> {
    auth.require_admin()?;
    state.store().environment(id).await?;
    state.store().registry(registry).await?;
    let p: AccessUpdate = parse_body(&body)?;
    if p.unrestricted {
        state.store().clear_registry_access(registry, id).await?;
        return Ok(StatusCode::NO_CONTENT);
    }
    let ids = |m: &std::collections::BTreeMap<String, serde_json::Value>| -> ApiResult<Vec<i64>> {
        m.keys().map(|k| k.parse().map_err(|_| ApiError::bad_request(format!("Invalid id {k}")))).collect()
    };
    let a = crane_store::RegistryAccess {
        registry_id: registry,
        environment_id: id,
        users: ids(&p.useraccesspolicies)?,
        teams: ids(&p.teamaccesspolicies)?,
        namespaces: p.namespaces,
    };
    for u in &a.users {
        state.store().user(*u).await.map_err(|_| ApiError::bad_request(format!("Unknown user {u}")))?;
    }
    for t in &a.teams {
        state.store().team(*t).await.map_err(|_| ApiError::bad_request(format!("Unknown team {t}")))?;
    }
    state.store().set_registry_access(&a).await?;
    Ok(StatusCode::NO_CONTENT)
}

type AccessView = Vec<crane_store::RegistryAccess>;

/// Access rows, shown to administrators only.
async fn accesses_view(state: &AppState, auth: &Auth) -> ApiResult<AccessView> {
    Ok(if auth.principal.is_admin() { state.store().registry_accesses().await? } else { vec![] })
}

fn with_access(mut r: Registry, rows: &AccessView) -> Registry {
    let policy = |ids: &[i64]| -> serde_json::Map<String, serde_json::Value> {
        ids.iter().map(|i| (i.to_string(), serde_json::json!({"RoleId": 0}))).collect()
    };
    r.registry_accesses = rows
        .iter()
        .filter(|a| a.registry_id == r.id)
        .map(|a| {
            (
                a.environment_id.to_string(),
                serde_json::json!({"UserAccessPolicies": policy(&a.users), "TeamAccessPolicies": policy(&a.teams),
                    "Namespaces": a.namespaces}),
            )
        })
        .collect();
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn management_tls_material_is_checked() {
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = rcgen::CertificateParams::new(vec!["registry.test".into()]).unwrap().self_signed(&key).unwrap();
        let (cert, key) = (cert.pem().into_bytes(), key.serialize_pem().into_bytes());
        let m = Management {
            tls: true,
            ca_pem: cert.clone(),
            cert_pem: cert.clone(),
            key_pem: key.clone(),
            ..Default::default()
        };
        assert!(m.client().is_ok());
        assert!(pem_blocks(&key, "PRIVATE KEY", "key").is_ok());
        assert!(pem_blocks(&cert, "PRIVATE KEY", "key").is_err(), "wrong block type");
        assert!(pem_blocks(b"-----BEGIN CERTIFICATE-----\nx\n", "CERTIFICATE", "ca").is_err(), "no end");
        assert!(
            pem_blocks(b"-----BEGIN CERTIFICATE-----\n!!\n-----END CERTIFICATE-----", "CERTIFICATE", "ca").is_err()
        );
        assert!(pem_blocks(b"plain text", "CERTIFICATE", "ca").is_err());
        let swapped = Management { cert_pem: key, key_pem: cert, ..Default::default() };
        assert!(swapped.client().is_err());
    }
}
