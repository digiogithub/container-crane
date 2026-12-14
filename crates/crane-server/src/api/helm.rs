//! Helm: user chart repositories, chart browsing and releases (ADR 0012).
//!
//! Releases are managed by running `helm` with a kubeconfig holding a short-lived token
//! of the user's own ServiceAccount (the kubectl shell's, ADR 0007), so Kubernetes
//! enforces the same limits the user has elsewhere. Only the global repository and the
//! user's own repositories can be used as chart sources.

use std::collections::BTreeSet;
use std::time::Duration;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use crane_core::model::{Environment, EnvironmentKind};
use crane_core::rbac::{Access, Permission, Target, effective_access};
use serde::Deserialize;
use serde_json::{Value, json};

use super::auth::Auth;
use super::error::{ApiError, ApiResult, parse_body};
use crate::helm::{self as h, HelmError, Inputs};
use crate::state::AppState;

const TOKEN_LIFETIME: Duration = Duration::from_secs(900);
const SHOW_TIMEOUT: Duration = Duration::from_secs(120);
const RELEASE_TIMEOUT: Duration = Duration::from_secs(600);
const MAX_INDEX: usize = 32 << 20;
const MAX_VALUES: usize = 1 << 20;

fn helm_err(e: HelmError) -> ApiError {
    match e {
        HelmError::Spawn(e) => {
            ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "helm is not available on the server", e.to_string())
        }
        HelmError::Timeout(d) => ApiError::new(StatusCode::GATEWAY_TIMEOUT, "helm timed out", format!("{d:?}")),
        HelmError::Failed(m) if m.contains("release: not found") => ApiError::not_found(m),
        HelmError::Failed(m) => ApiError::bad_request(m),
        HelmError::Io(e) => ApiError::internal(e),
    }
}

fn normalize(url: &str) -> String {
    url.trim().trim_end_matches('/').to_owned()
}

fn check_url(url: &str) -> ApiResult<()> {
    let lower = url.to_ascii_lowercase();
    if (lower.starts_with("https://") || lower.starts_with("http://"))
        && url.len() <= 2048
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        Ok(())
    } else {
        Err(ApiError::bad_request("The repository must be an http(s) URL"))
    }
}

/// The repository, if the caller may use it (global or one of theirs).
async fn allowed_repo(state: &AppState, auth: &Auth, repo: &str) -> ApiResult<String> {
    let repo = normalize(repo);
    if repo.is_empty() {
        return Err(ApiError::bad_request("repo is required"));
    }
    let global = normalize(&state.helm_repository().await);
    if repo == global || state.store().helm_repositories(auth.user.id).await?.iter().any(|r| normalize(&r.url) == repo)
    {
        return Ok(repo);
    }
    Err(ApiError::forbidden("Add this repository to your Helm repositories first"))
}

// --- User repositories -----------------------------------------------------------------

fn self_or_admin(auth: &Auth, id: i64) -> ApiResult<()> {
    if auth.user.id == id || auth.principal.is_admin() { Ok(()) } else { Err(ApiError::forbidden("Not your account")) }
}

/// `GET /api/users/{id}/helm/repositories`.
pub async fn repositories(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    self_or_admin(&auth, id)?;
    let repos = state.store().helm_repositories(id).await?;
    Ok(Json(json!({
        "GlobalRepository": state.helm_repository().await,
        "UserRepositories": repos.iter().map(|r| json!({"Id": r.id, "UserId": r.user_id, "URL": r.url})).collect::<Vec<_>>(),
    })))
}

#[derive(Debug, Deserialize)]
struct RepoPayload {
    #[serde(default)]
    url: String,
}

/// `POST /api/users/{id}/helm/repositories` `{"url"}`: must serve an `index.yaml`.
pub async fn add_repository(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    self_or_admin(&auth, id)?;
    let p: RepoPayload = parse_body(&body)?;
    let url = normalize(&p.url);
    check_url(&url)?;
    fetch_index(&state, &url)
        .await
        .map_err(|e| ApiError::bad_request(format!("Not a Helm repository: {}", e.details)))?;
    let r = state.store().add_helm_repository(id, &url).await?;
    Ok(Json(json!({"Id": r.id, "UserId": r.user_id, "URL": r.url})))
}

/// `DELETE /api/users/{id}/helm/repositories/{repo}`.
pub async fn delete_repository(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, repo)): Path<(i64, i64)>,
) -> ApiResult<StatusCode> {
    self_or_admin(&auth, id)?;
    state.store().delete_helm_repository(id, repo).await?;
    Ok(StatusCode::NO_CONTENT)
}

// --- Charts ----------------------------------------------------------------------------

async fn fetch_index(state: &AppState, repo: &str) -> ApiResult<Value> {
    let bad = |d: String| ApiError::new(StatusCode::BAD_GATEWAY, "Unable to read the repository index", d);
    let res = state.http().get(format!("{repo}/index.yaml")).send().await.map_err(|e| bad(e.to_string()))?;
    if !res.status().is_success() {
        return Err(bad(res.status().to_string()));
    }
    let bytes = res.bytes().await.map_err(|e| bad(e.to_string()))?;
    if bytes.len() > MAX_INDEX {
        return Err(bad("index too large".into()));
    }
    let v: Value = serde_yaml_ng::from_slice(&bytes).map_err(|e| bad(e.to_string()))?;
    if !v.get("entries").is_some_and(Value::is_object) {
        return Err(bad("no chart entries".into()));
    }
    Ok(v)
}

#[derive(Debug, Deserialize)]
pub struct ChartQuery {
    #[serde(default)]
    repo: String,
    #[serde(default)]
    chart: String,
    #[serde(default)]
    version: String,
}

/// `GET /api/templates/helm?repo=`: the repository index as JSON.
pub async fn charts(State(state): State<AppState>, auth: Auth, Query(q): Query<ChartQuery>) -> ApiResult<Json<Value>> {
    let repo = allowed_repo(&state, &auth, &q.repo).await?;
    Ok(Json(fetch_index(&state, &repo).await?))
}

fn valid_chart(c: &str) -> bool {
    !c.is_empty()
        && c.len() <= 253
        && !c.starts_with(['-', '.'])
        && c.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
}

fn valid_version(v: &str) -> bool {
    v.len() <= 128 && !v.starts_with('-') && v.chars().all(|c| c.is_ascii_alphanumeric() || "._-+~^<>=*, ".contains(c))
}

/// `GET /api/templates/helm/{command}?repo=&chart=&version=` (`values`, `readme`, `chart`).
pub async fn chart_info(
    State(state): State<AppState>,
    auth: Auth,
    Path(command): Path<String>,
    Query(q): Query<ChartQuery>,
) -> ApiResult<Response> {
    if !matches!(command.as_str(), "values" | "readme" | "chart") {
        return Err(ApiError::bad_request("command must be values, readme or chart"));
    }
    let repo = allowed_repo(&state, &auth, &q.repo).await?;
    if !valid_chart(&q.chart) || !valid_version(&q.version) {
        return Err(ApiError::bad_request("Invalid chart or version"));
    }
    let mut args = vec!["show".to_owned(), command, q.chart, "--repo".into(), repo];
    if !q.version.is_empty() {
        args.extend(["--version".into(), q.version]);
    }
    let out = h::run(&state.config().helm_bin, &args, Inputs::default(), SHOW_TIMEOUT).await.map_err(helm_err)?;
    let mut res = out.into_response();
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
    Ok(res)
}

// --- Releases --------------------------------------------------------------------------

/// What one release call runs with.
struct Ctx {
    access: Access,
    /// Namespaces a namespace-restricted user may use (always with `default`).
    namespaces: BTreeSet<String>,
    kubeconfig: String,
}

impl Ctx {
    fn check_namespace(&self, ns: &str) -> ApiResult<()> {
        if !super::stacks::valid_namespace(ns) {
            return Err(ApiError::bad_request("Invalid namespace"));
        }
        if self.access.namespace_restricted && !self.access.admin && ns != "default" && !self.namespaces.contains(ns) {
            return Err(ApiError::forbidden(format!("No access to namespace {ns}")));
        }
        Ok(())
    }
}

async fn ctx(state: &AppState, auth: &Auth, env_id: i64, p: Permission) -> ApiResult<Ctx> {
    let env: Environment = state.store().environment(env_id).await?;
    if !matches!(env.kind, EnvironmentKind::KubernetesLocal | EnvironmentKind::KubernetesKubeconfig) {
        return Err(ApiError::bad_request("Helm needs a Kubernetes environment reachable directly"));
    }
    let b = state.store().role_bindings_for(auth.user.id, &auth.principal.teams).await?;
    let access = effective_access(&auth.principal, Target { environment: env.id, group: env.group_id }, &b);
    if !access.has_any() {
        return Err(ApiError::forbidden("No access to this environment"));
    }
    if !access.allows(p) {
        return Err(ApiError::forbidden(format!("Missing permission {}", p.as_str())));
    }
    let namespaces = if access.admin || !access.namespace_restricted {
        BTreeSet::new()
    } else {
        state.store().namespaces_for(env.id, auth.user.id, &auth.principal.teams).await?
    };
    let grant = crane_kube::shell::grant(&access, &namespaces)
        .map_err(|_| ApiError::forbidden("No Kubernetes access in this environment"))?;
    let unreachable =
        |e: String| ApiError::new(StatusCode::BAD_GATEWAY, "Unable to reach the Kubernetes environment", e);
    let client = state.kube_client(&env).await.map_err(|e| unreachable(e.to_string()))?;
    let cfg = state.kube_config(&env).await.map_err(|e| unreachable(e.to_string()))?;
    let spec = crane_kube::shell::ShellSpec {
        namespace: state.config().kubectl_shell_namespace.clone(),
        user_id: auth.user.id,
        image: state.config().kubectl_shell_image.clone(),
        grant,
        lifetime: TOKEN_LIFETIME,
    };
    let token =
        crane_kube::helm::user_token(&client, &spec, TOKEN_LIFETIME).await.map_err(|e| unreachable(e.to_string()))?;
    Ok(Ctx { access, namespaces, kubeconfig: crane_kube::helm::user_kubeconfig(&cfg, &token, "default") })
}

async fn run_json(state: &AppState, c: &Ctx, args: Vec<String>, values: Option<&str>) -> ApiResult<Value> {
    let inputs = Inputs { kubeconfig: Some(&c.kubeconfig), values };
    let out = h::run(&state.config().helm_bin, &args, inputs, RELEASE_TIMEOUT).await.map_err(helm_err)?;
    if out.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(&out).map_err(|e| ApiError::internal(format!("unexpected helm output: {e}")))
}

fn args(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| (*s).to_owned()).collect()
}

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    namespace: String,
    #[serde(default)]
    filter: String,
    #[serde(default)]
    selector: String,
}

/// `GET /api/endpoints/{id}/kubernetes/helm?namespace=&filter=&selector=`.
pub async fn releases(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    Query(q): Query<ListQuery>,
) -> ApiResult<Json<Value>> {
    let c = ctx(&state, &auth, id, Permission::ResourceRead).await?;
    // Every state, spelled out: `--all` exists in Helm 3 only.
    let mut base =
        args(&["list", "--deployed", "--failed", "--pending", "--superseded", "--uninstalling", "--output", "json"]);
    if !q.filter.is_empty() {
        base.extend(["--filter".into(), q.filter.clone()]);
    }
    if !q.selector.is_empty() {
        base.extend(["--selector".into(), q.selector.clone()]);
    }
    let scopes: Vec<Option<String>> = if !q.namespace.is_empty() {
        c.check_namespace(&q.namespace)?;
        vec![Some(q.namespace.clone())]
    } else if c.access.namespace_restricted && !c.access.admin {
        let mut all = c.namespaces.clone();
        all.insert("default".into());
        all.into_iter().map(Some).collect()
    } else {
        vec![None]
    };
    let mut out = Vec::new();
    for ns in scopes {
        let mut a = base.clone();
        match ns {
            Some(n) => a.extend(["--namespace".into(), n]),
            None => a.push("--all-namespaces".into()),
        }
        if let Value::Array(items) = run_json(&state, &c, a, None).await? {
            out.extend(items);
        }
    }
    Ok(Json(Value::Array(out)))
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
struct InstallPayload {
    #[serde(default)]
    name: String,
    #[serde(default)]
    repo: String,
    #[serde(default)]
    chart: String,
    #[serde(default)]
    namespace: String,
    #[serde(default)]
    values: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    atomic: bool,
}

#[derive(Debug, Deserialize)]
pub struct DryRunQuery {
    #[serde(default, rename = "dryRun")]
    dry_run: bool,
}

fn valid_release(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 53
        && n.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && n.ends_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '.')
}

/// `POST /api/endpoints/{id}/kubernetes/helm?dryRun=`: install or upgrade
/// `{Name, Repo, Chart, Namespace, Values, Version, Atomic}`.
pub async fn install(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    Query(q): Query<DryRunQuery>,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let p: InstallPayload = parse_body(&body)?;
    if !valid_release(&p.name) {
        return Err(ApiError::bad_request("Name must be a DNS-1123 name of at most 53 characters"));
    }
    if !valid_chart(&p.chart) || !valid_version(&p.version) {
        return Err(ApiError::bad_request("Invalid chart or version"));
    }
    if p.values.len() > MAX_VALUES {
        return Err(ApiError::bad_request("Values are too large"));
    }
    if !p.values.trim().is_empty() {
        let v: serde_yaml_ng::Value =
            serde_yaml_ng::from_str(&p.values).map_err(|e| ApiError::bad_request(format!("Invalid values: {e}")))?;
        if !v.is_mapping() && !v.is_null() {
            return Err(ApiError::bad_request("Values must be a YAML mapping"));
        }
    }
    let repo = allowed_repo(&state, &auth, &p.repo).await?;
    let namespace = if p.namespace.trim().is_empty() { "default".to_owned() } else { p.namespace.trim().to_owned() };
    let c = ctx(&state, &auth, id, Permission::Create).await?;
    c.check_namespace(&namespace)?;
    let mut a = args(&["upgrade", "--install"]);
    a.extend([p.name.clone(), p.chart.clone(), "--repo".into(), repo, "--namespace".into(), namespace]);
    a.extend(args(&["--output", "json"]));
    if !p.version.is_empty() {
        a.extend(["--version".into(), p.version.clone()]);
    }
    if p.atomic {
        a.push("--atomic".into());
    }
    if q.dry_run {
        a.push("--dry-run=server".into());
    }
    let values = (!p.values.trim().is_empty()).then_some(p.values.as_str());
    if values.is_some() {
        a.extend(["--values".into(), "{values}".into()]);
    }
    let release = run_json(&state, &c, a, values).await?;
    tracing::info!(env = id, user = %auth.user.username, release = %p.name, dry_run = q.dry_run, "helm install/upgrade");
    Ok(Json(release))
}

#[derive(Debug, Deserialize)]
pub struct ReleaseQuery {
    #[serde(default)]
    namespace: String,
    #[serde(default)]
    revision: Option<u32>,
}

impl ReleaseQuery {
    fn namespace(&self) -> String {
        if self.namespace.is_empty() { "default".into() } else { self.namespace.clone() }
    }
}

fn check_release(name: &str) -> ApiResult<()> {
    if valid_release(name) { Ok(()) } else { Err(ApiError::bad_request("Invalid release name")) }
}

/// `GET /api/endpoints/{id}/kubernetes/helm/{release}?namespace=&revision=`: status,
/// values and manifest.
pub async fn release(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, name)): Path<(i64, String)>,
    Query(q): Query<ReleaseQuery>,
) -> ApiResult<Json<Value>> {
    check_release(&name)?;
    let c = ctx(&state, &auth, id, Permission::ResourceRead).await?;
    let ns = q.namespace();
    c.check_namespace(&ns)?;
    let rev: Vec<String> = q.revision.map(|r| vec!["--revision".into(), r.to_string()]).unwrap_or_default();
    let with = |mut base: Vec<String>| {
        base.extend(["--namespace".into(), ns.clone()]);
        base.extend(rev.iter().cloned());
        base
    };
    // Independent helm calls run concurrently (each one takes a second or more).
    let inputs = Inputs { kubeconfig: Some(&c.kubeconfig), values: None };
    let manifest_args = with(args(&["get", "manifest", &name]));
    let (status, values, manifest, hist) = tokio::join!(
        run_json(&state, &c, with(args(&["status", &name, "--output", "json"])), None),
        // The values the user supplied: what an upgrade should start from.
        run_json(&state, &c, with(args(&["get", "values", &name, "--output", "json"])), None),
        h::run(&state.config().helm_bin, &manifest_args, inputs, RELEASE_TIMEOUT),
        run_json(&state, &c, args(&["history", &name, "--output", "json", "--namespace", &ns]), None),
    );
    let mut status = status?;
    let values = values?;
    let manifest = manifest.map_err(helm_err)?;
    if let Some(o) = status.as_object_mut() {
        // Helm 4's status has no chart: take it from the history row of this revision.
        if o.get("chart").is_none_or(Value::is_null) {
            let revision = o.get("version").and_then(Value::as_i64);
            let row = hist.ok().and_then(|h| {
                h.as_array().and_then(|rows| {
                    rows.iter().find(|r| r.get("revision").and_then(Value::as_i64) == revision).cloned()
                })
            });
            if let Some(chart) = row.as_ref().and_then(|r| r.get("chart")) {
                o.insert("chart".into(), chart.clone());
            }
            if let Some(app) = row.as_ref().and_then(|r| r.get("app_version")) {
                o.insert("app_version".into(), app.clone());
            }
        }
        o.insert("values".into(), if values.is_null() { json!({}) } else { values });
        o.insert("manifest".into(), json!(manifest));
    }
    Ok(Json(status))
}

/// `GET /api/endpoints/{id}/kubernetes/helm/{release}/history?namespace=`.
pub async fn history(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, name)): Path<(i64, String)>,
    Query(q): Query<ReleaseQuery>,
) -> ApiResult<Json<Value>> {
    check_release(&name)?;
    let c = ctx(&state, &auth, id, Permission::ResourceRead).await?;
    let ns = q.namespace();
    c.check_namespace(&ns)?;
    Ok(Json(run_json(&state, &c, args(&["history", &name, "--output", "json", "--namespace", &ns]), None).await?))
}

/// `POST /api/endpoints/{id}/kubernetes/helm/{release}/rollback?namespace=&revision=`
/// (no revision: the previous one).
pub async fn rollback(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, name)): Path<(i64, String)>,
    Query(q): Query<ReleaseQuery>,
) -> ApiResult<Json<Value>> {
    check_release(&name)?;
    let c = ctx(&state, &auth, id, Permission::Create).await?;
    let ns = q.namespace();
    c.check_namespace(&ns)?;
    let mut a = args(&["rollback", &name]);
    if let Some(r) = q.revision {
        a.push(r.to_string());
    }
    a.extend(["--namespace".into(), ns.clone()]);
    let inputs = Inputs { kubeconfig: Some(&c.kubeconfig), values: None };
    h::run(&state.config().helm_bin, &a, inputs, RELEASE_TIMEOUT).await.map_err(helm_err)?;
    tracing::info!(env = id, user = %auth.user.username, release = %name, "helm rollback");
    let status = run_json(&state, &c, args(&["status", &name, "--output", "json", "--namespace", &ns]), None).await?;
    Ok(Json(status))
}

/// `DELETE /api/endpoints/{id}/kubernetes/helm/{release}?namespace=`.
pub async fn uninstall(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, name)): Path<(i64, String)>,
    Query(q): Query<ReleaseQuery>,
) -> ApiResult<StatusCode> {
    check_release(&name)?;
    let c = ctx(&state, &auth, id, Permission::Delete).await?;
    let ns = q.namespace();
    c.check_namespace(&ns)?;
    let inputs = Inputs { kubeconfig: Some(&c.kubeconfig), values: None };
    h::run(&state.config().helm_bin, &args(&["uninstall", &name, "--namespace", &ns]), inputs, RELEASE_TIMEOUT)
        .await
        .map_err(helm_err)?;
    tracing::info!(env = id, user = %auth.user.username, release = %name, "helm uninstall");
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(valid_release("my-app.v1"));
        assert!(!valid_release("My-App") && !valid_release("-x") && !valid_release(&"a".repeat(54)));
        assert!(valid_chart("nginx") && valid_chart("my_chart-2.0"));
        assert!(!valid_chart("../x") && !valid_chart("a/b") && !valid_chart("--set") && !valid_chart(""));
        assert!(valid_version("") && valid_version("^1.2.0") && valid_version(">=1.0, <2"));
        assert!(!valid_version("--repo") && !valid_version("1;rm"));
        assert_eq!(normalize(" https://charts.example/ "), "https://charts.example");
    }
}
