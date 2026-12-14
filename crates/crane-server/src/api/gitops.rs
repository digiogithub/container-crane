//! `/api/gitops/*`: Git sources and the workflows deployed from them (ADR 0017).
//!
//! Sources are stored with their own credentials and access rules. Workflows are a view
//! over Git stacks, linked to sources by normalised repository URL.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use crane_compat::gitops::{
    Artifact, ArtifactFile, Connection, FilePreview, GitSettings, Phase, Source, SourceAccess, SourceCreate,
    SourceDetail, SourceItem, SourceUpdate, SourceWorkflow, StatusSummary, Target, TestResult, Workflow,
    WorkflowStatus, status_code,
};
use crane_core::rbac::Permission;
use crane_store::{GitSource, StackRecord};
use serde_json::{Value, json};

use super::auth::Auth;
use super::error::{ApiError, ApiResult};
use crate::git::{self as g, Credentials, Remote};
use crate::state::AppState;

const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
/// Largest file `repo/file/preview` returns.
const PREVIEW_MAX: u64 = 1 << 20;

type Q = Query<BTreeMap<String, String>>;

fn parse<T: serde::de::DeserializeOwned>(body: &[u8]) -> ApiResult<T> {
    crane_compat::input::parse(body).map_err(|e| ApiError::bad_request(e.to_string()))
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Repository URL for comparison: scheme and host lower-cased, trailing `/` and `.git`
/// removed.
pub fn normalize_url(url: &str) -> String {
    let u = url.trim().trim_end_matches('/');
    let u = u.strip_suffix(".git").unwrap_or(u);
    match u.split_once("://") {
        Some((scheme, rest)) => {
            let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
            format!("{}://{}/{}", scheme.to_ascii_lowercase(), host.to_ascii_lowercase(), path)
        }
        None => u.to_owned(),
    }
}

fn is_admin(auth: &Auth) -> bool {
    auth.principal.is_admin()
}

fn visible(auth: &Auth, s: &GitSource) -> bool {
    if is_admin(auth) {
        return true;
    }
    if s.administrators_only {
        return false;
    }
    let uid = auth.user.id;
    s.public
        || s.owner_id == Some(uid)
        || s.user_ids.contains(&uid)
        || s.team_ids.iter().any(|t| auth.principal.teams.contains(t))
}

fn can_edit(auth: &Auth, s: &GitSource) -> bool {
    is_admin(auth) || (s.owner_id == Some(auth.user.id) && !s.administrators_only)
}

async fn load(state: &AppState, auth: &Auth, id: i64) -> ApiResult<GitSource> {
    ensure_sources(state).await?;
    let s = state.store().git_source(id).await?;
    if !visible(auth, &s) {
        // As if it did not exist: its name and URL are not the caller's to know.
        return Err(ApiError::not_found("Source not found"));
    }
    Ok(s)
}

fn validate_interval(i: &str) -> ApiResult<()> {
    if i.trim().is_empty() || g::parse_interval(i).is_some() {
        Ok(())
    } else {
        Err(ApiError::bad_request("Invalid interval (e.g. 5m, 1h; at least 1m)"))
    }
}

fn validate_name(n: &str) -> ApiResult<()> {
    let n = n.trim();
    if n.is_empty() || n.len() > 200 || n.chars().any(char::is_control) {
        return Err(ApiError::bad_request("A source needs a name (at most 200 characters)"));
    }
    Ok(())
}

async fn credentials(state: &AppState, s: &GitSource) -> ApiResult<Option<Credentials>> {
    let Some(sid) = s.password_secret else { return Ok(None) };
    let pw = state.secrets().decrypt(&state.store().secret(sid).await?).map_err(ApiError::internal)?;
    Ok(Some(Credentials { username: s.username.clone(), password: String::from_utf8(pw).map_err(ApiError::internal)? }))
}

/// `git ls-remote` of the default branch; the error text on failure.
async fn check_remote(state: &AppState, remote: &Remote) -> Result<(), String> {
    g::validate_url(&remote.url).map_err(|e| e.to_string())?;
    let scratch = state.config().data.join("gitops").join(format!("check-{}", uuid::Uuid::new_v4()));
    g::remote_head(remote, &scratch, CHECK_TIMEOUT).await.map(|_| ()).map_err(|e| e.to_string())
}

async fn remote_of(state: &AppState, s: &GitSource) -> ApiResult<Remote> {
    Ok(Remote {
        url: s.url.clone(),
        reference: String::new(),
        credentials: credentials(state, s).await?,
        skip_tls_verify: s.tls_skip_verify,
    })
}

/// Checks a stored source and records the result.
async fn check_stored(state: &AppState, s: &GitSource) -> ApiResult<TestResult> {
    let result = check_remote(state, &remote_of(state, s).await?).await;
    let error = result.err().unwrap_or_default();
    state.store().set_git_source_status(s.id, &error, now()).await?;
    Ok(TestResult { success: error.is_empty(), error })
}

/// Creates a source for every Git stack URL without one (ADR 0017): owned by the stack's
/// creator, private, with the stack's credentials copied.
pub async fn ensure_sources(state: &AppState) -> ApiResult<()> {
    static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = LOCK.lock().await;
    let sources = state.store().git_sources().await?;
    let mut known: BTreeSet<String> = sources.iter().map(|s| normalize_url(&s.url)).collect();
    let mut names: BTreeSet<String> = sources.iter().map(|s| s.name.clone()).collect();
    for st in state.store().stacks().await? {
        let Some(git) = &st.git else { continue };
        let key = normalize_url(&git.url);
        if !known.insert(key) {
            continue;
        }
        let base = git.url.trim_end_matches('/').rsplit('/').next().unwrap_or("repository");
        let base = base.strip_suffix(".git").unwrap_or(base);
        let base = if base.is_empty() { "repository" } else { base };
        let mut name = base.to_owned();
        let mut n = 2;
        while names.contains(&name) {
            name = format!("{base}-{n}");
            n += 1;
        }
        names.insert(name.clone());
        let password_secret = match git.password_secret {
            Some(sid) => {
                Some(state.store().put_secret("gitops_source_password", &state.store().secret(sid).await?).await?)
            }
            None => None,
        };
        let owner_id = state.store().user_by_username(&st.created_by).await.ok().map(|u| u.user.id);
        let s = GitSource {
            name,
            url: git.url.clone(),
            username: git.username.clone(),
            password_secret,
            tls_skip_verify: git.skip_tls_verify,
            owner_id,
            ..Default::default()
        };
        let created = state.store().create_git_source(&s).await?;
        tracing::info!(source = created.id, stack = st.id, "GitOps source created for an existing Git stack");
    }
    Ok(())
}

/// Workflows (Git stacks) and templates per normalised URL.
struct Usage {
    stacks: Vec<StackRecord>,
    template_urls: Vec<String>,
}

impl Usage {
    async fn load(state: &AppState) -> ApiResult<Self> {
        let stacks = state.store().stacks().await?.into_iter().filter(|s| s.git.is_some()).collect();
        let template_urls = state
            .store()
            .custom_templates()
            .await?
            .into_iter()
            .filter_map(|t| t.git.map(|g| normalize_url(&g.url)))
            .collect();
        Ok(Self { stacks, template_urls })
    }

    fn stacks_of<'a>(&'a self, s: &GitSource) -> impl Iterator<Item = &'a StackRecord> {
        let key = normalize_url(&s.url);
        self.stacks.iter().filter(move |st| st.git.as_ref().is_some_and(|g| normalize_url(&g.url) == key))
    }

    fn in_use(&self, s: &GitSource) -> bool {
        self.stacks_of(s).next().is_some() || self.template_urls.contains(&normalize_url(&s.url))
    }
}

fn stored_dto(s: &GitSource) -> Source {
    Source {
        id: s.id,
        name: s.name.clone(),
        kind: 1,
        git: GitSettings {
            url: s.url.clone(),
            tls_skip_verify: s.tls_skip_verify,
            authentication: (!s.username.is_empty()).then(|| json!({"Username": s.username})),
        },
        interval: s.interval.clone(),
        last_sync: s.last_sync,
        owner_id: s.owner_id.unwrap_or(0),
        administrators_only: s.administrators_only,
        public: s.public,
        user_accesses: s.user_ids.clone(),
        team_accesses: s.team_ids.clone(),
        status: status_code(&s.status),
        status_error: s.status_error.clone(),
    }
}

fn item_dto(s: &GitSource, usage: &Usage) -> SourceItem {
    let stacks: Vec<_> = usage.stacks_of(s).collect();
    let envs: BTreeSet<i64> = stacks.iter().map(|st| st.environment_id).collect();
    SourceItem {
        id: s.id,
        name: s.name.clone(),
        kind: "git".into(),
        url: s.url.clone(),
        interval: s.interval.clone(),
        last_sync: s.last_sync,
        status: s.status.clone(),
        error: s.status_error.clone(),
        used_by: stacks.len() as i64,
        environments: envs.len() as i64,
    }
}

fn detail_dto(s: &GitSource) -> SourceDetail {
    SourceDetail {
        id: s.id,
        name: s.name.clone(),
        kind: "git".into(),
        url: s.url.clone(),
        interval: s.interval.clone(),
        last_sync: s.last_sync,
        status: s.status.clone(),
        error: s.status_error.clone(),
        access: SourceAccess { public: s.public, users: s.user_ids.clone(), teams: s.team_ids.clone() },
        connection: Connection {
            authentication: (!s.username.is_empty()).then(|| json!({"username": s.username})),
            tls_skip_verify: s.tls_skip_verify,
        },
    }
}

/// Search, filter, sort and page a list (`search`, `status`, `type`, `sort`, `order`,
/// `start`, `limit`); the total before paging goes in `X-Total-Count`.
fn page<T>(
    mut items: Vec<T>,
    q: &BTreeMap<String, String>,
    text: impl Fn(&T) -> String,
    key: impl Fn(&T, &str) -> String,
) -> (HeaderMap, Vec<T>) {
    if let Some(s) = q.get("search").map(|s| s.to_lowercase()).filter(|s| !s.is_empty()) {
        items.retain(|i| text(i).to_lowercase().contains(&s));
    }
    if let Some(sort) = q.get("sort").filter(|s| !s.is_empty()) {
        items.sort_by_cached_key(|i| key(i, sort));
        if q.get("order").is_some_and(|o| o.eq_ignore_ascii_case("desc")) {
            items.reverse();
        }
    }
    let total = items.len();
    let start = q.get("start").and_then(|s| s.parse().ok()).unwrap_or(0usize).min(total);
    let limit = q.get("limit").and_then(|s| s.parse().ok()).filter(|l: &usize| *l > 0).unwrap_or(total);
    let items = items.into_iter().skip(start).take(limit).collect();
    let mut h = HeaderMap::new();
    h.insert("x-total-count", HeaderValue::from(total));
    (h, items)
}

fn filter_values(q: &BTreeMap<String, String>, key: &str) -> Option<Vec<String>> {
    q.get(key).filter(|v| !v.is_empty()).map(|v| v.split(',').map(|s| s.trim().to_lowercase()).collect())
}

// --- sources ----------------------------------------------------------------------------

/// `GET /api/gitops/sources`.
pub async fn list_sources(
    State(state): State<AppState>,
    auth: Auth,
    Query(q): Q,
) -> ApiResult<(HeaderMap, Json<Vec<SourceItem>>)> {
    ensure_sources(&state).await?;
    let usage = Usage::load(&state).await?;
    let mut items: Vec<SourceItem> =
        state.store().git_sources().await?.iter().filter(|s| visible(&auth, s)).map(|s| item_dto(s, &usage)).collect();
    if let Some(st) = filter_values(&q, "status") {
        items.retain(|i| st.contains(&i.status));
    }
    if let Some(t) = filter_values(&q, "type") {
        items.retain(|i| t.contains(&i.kind));
    }
    let (h, items) = page(
        items,
        &q,
        |i| format!("{} {}", i.name, i.url),
        |i, k| match k {
            "url" => i.url.to_lowercase(),
            "status" => i.status.clone(),
            "lastSync" => format!("{:020}", i.last_sync),
            "usedBy" => format!("{:020}", i.used_by),
            _ => i.name.to_lowercase(),
        },
    );
    Ok((h, Json(items)))
}

/// `GET /api/gitops/sources/summary`.
pub async fn sources_summary(State(state): State<AppState>, auth: Auth) -> ApiResult<Json<StatusSummary>> {
    ensure_sources(&state).await?;
    let mut sum = StatusSummary::default();
    for s in state.store().git_sources().await?.iter().filter(|s| visible(&auth, s)) {
        sum.add(&s.status);
    }
    Ok(Json(sum))
}

/// `POST /api/gitops/sources/git`: 201 with the source, checked once.
pub async fn create_source(
    State(state): State<AppState>,
    auth: Auth,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Source>)> {
    let p: SourceCreate = parse(&body)?;
    validate_name(&p.name)?;
    g::validate_url(p.url.trim()).map_err(|e| ApiError::bad_request(e.to_string()))?;
    validate_interval(&p.interval)?;
    if p.administratorsonly && !is_admin(&auth) {
        return Err(ApiError::forbidden("Only administrators create administrator-only sources"));
    }
    let auth_p = p.authentication.unwrap_or_default();
    let password_secret = if auth_p.password.is_empty() {
        None
    } else {
        let ct = state.secrets().encrypt(auth_p.password.as_bytes()).map_err(ApiError::internal)?;
        Some(state.store().put_secret("gitops_source_password", &ct).await?)
    };
    let s = GitSource {
        name: p.name.trim().to_owned(),
        url: p.url.trim().to_owned(),
        username: auth_p.username.trim().to_owned(),
        password_secret,
        tls_skip_verify: p.tlsskipverify,
        interval: p.interval.trim().to_owned(),
        owner_id: Some(auth.user.id),
        administrators_only: p.administratorsonly,
        public: p.public,
        user_ids: p.useraccesses,
        team_ids: p.teamaccesses,
        ..Default::default()
    };
    let created = match state.store().create_git_source(&s).await {
        Ok(c) => c,
        Err(e) => {
            if let Some(sid) = password_secret {
                let _ = state.store().delete_secret(sid).await;
            }
            return Err(e.into());
        }
    };
    check_stored(&state, &created).await?;
    tracing::info!(source = created.id, user = %auth.user.username, "GitOps source created");
    Ok((StatusCode::CREATED, Json(stored_dto(&state.store().git_source(created.id).await?))))
}

/// `POST /api/gitops/sources/test`: checks unsaved connection details.
pub async fn test_new(State(state): State<AppState>, _auth: Auth, body: Bytes) -> ApiResult<Json<TestResult>> {
    let p: SourceCreate = parse(&body)?;
    let a = p.authentication.unwrap_or_default();
    let remote = Remote {
        url: p.url.trim().to_owned(),
        reference: String::new(),
        credentials: (!a.password.is_empty()).then_some(Credentials { username: a.username, password: a.password }),
        skip_tls_verify: p.tlsskipverify,
    };
    let error = check_remote(&state, &remote).await.err().unwrap_or_default();
    Ok(Json(TestResult { success: error.is_empty(), error }))
}

/// `GET /api/gitops/sources/{id}`.
pub async fn get_source(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> ApiResult<Json<SourceDetail>> {
    Ok(Json(detail_dto(&load(&state, &auth, id).await?)))
}

/// Applies an update payload to `s`; a new password is stored and the old secret id
/// returned for deletion once saved.
async fn apply_update(state: &AppState, s: &mut GitSource, p: SourceUpdate) -> ApiResult<Option<i64>> {
    if let Some(n) = p.name {
        validate_name(&n)?;
        s.name = n.trim().to_owned();
    }
    if let Some(u) = p.url {
        g::validate_url(u.trim()).map_err(|e| ApiError::bad_request(e.to_string()))?;
        s.url = u.trim().to_owned();
    }
    if let Some(i) = p.interval {
        validate_interval(&i)?;
        s.interval = i.trim().to_owned();
    }
    if let Some(t) = p.tlsskipverify {
        s.tls_skip_verify = t;
    }
    let mut old = None;
    if let Some(a) = p.authentication {
        s.username = a.username.trim().to_owned();
        if s.username.is_empty() {
            old = s.password_secret.take();
        } else if !a.password.is_empty() {
            let ct = state.secrets().encrypt(a.password.as_bytes()).map_err(ApiError::internal)?;
            old = s.password_secret.replace(state.store().put_secret("gitops_source_password", &ct).await?);
        }
    }
    Ok(old)
}

/// `PUT /api/gitops/sources/{id}` (owner or administrator): checked again after saving.
pub async fn update_source(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<Json<Source>> {
    let mut s = load(&state, &auth, id).await?;
    if !can_edit(&auth, &s) {
        return Err(ApiError::forbidden("Only the owner or an administrator edits a source"));
    }
    let p: SourceUpdate = parse(&body)?;
    let old = apply_update(&state, &mut s, p).await?;
    let saved = state.store().update_git_source(&s).await?;
    if let Some(sid) = old {
        state.store().delete_secret(sid).await?;
    }
    check_stored(&state, &saved).await?;
    Ok(Json(stored_dto(&state.store().git_source(id).await?)))
}

/// `PUT /api/gitops/sources/{id}/access` (administrators): `{public, users, teams}`.
pub async fn update_access(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<Json<Source>> {
    auth.require_admin()?;
    let mut s = load(&state, &auth, id).await?;
    let a: SourceAccess = parse(&body)?;
    (s.public, s.user_ids, s.team_ids) = (a.public, a.users, a.teams);
    Ok(Json(stored_dto(&state.store().update_git_source(&s).await?)))
}

/// `DELETE /api/gitops/sources/{id}` (owner or administrator): 409 while a stack or a
/// custom template uses the repository.
pub async fn delete_source(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    let s = load(&state, &auth, id).await?;
    if !can_edit(&auth, &s) {
        return Err(ApiError::forbidden("Only the owner or an administrator deletes a source"));
    }
    if Usage::load(&state).await?.in_use(&s) {
        return Err(ApiError::conflict("The source is used by a workflow or a custom template"));
    }
    state.store().delete_git_source(id).await?;
    if let Some(sid) = s.password_secret {
        state.store().delete_secret(sid).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/gitops/sources/{id}/test`: the stored settings (recorded as the source's
/// status), or, for the owner and administrators, the stored settings with the body's
/// overrides (not recorded; name and interval ignored).
pub async fn test_stored(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<Json<TestResult>> {
    let s = load(&state, &auth, id).await?;
    let p: SourceUpdate =
        if body.iter().all(u8::is_ascii_whitespace) { SourceUpdate::default() } else { parse(&body)? };
    let overrides = p.url.is_some() || p.authentication.is_some() || p.tlsskipverify.is_some();
    if !overrides {
        return Ok(Json(check_stored(&state, &s).await?));
    }
    if !can_edit(&auth, &s) {
        return Err(ApiError::forbidden("Only the owner or an administrator tests other settings"));
    }
    let mut remote = remote_of(&state, &s).await?;
    if let Some(u) = p.url {
        remote.url = u.trim().to_owned();
    }
    if let Some(t) = p.tlsskipverify {
        remote.skip_tls_verify = t;
    }
    if let Some(a) = p.authentication {
        let keep = remote.credentials.take().map(|c| c.password).unwrap_or_default();
        let password = if a.password.is_empty() { keep } else { a.password };
        remote.credentials =
            (!a.username.trim().is_empty()).then(|| Credentials { username: a.username.trim().to_owned(), password });
    }
    let error = check_remote(&state, &remote).await.err().unwrap_or_default();
    Ok(Json(TestResult { success: error.is_empty(), error }))
}

/// `GET /api/gitops/sources/{id}/workflows`: the visible workflows using the source.
pub async fn source_workflows(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> ApiResult<Json<Vec<SourceWorkflow>>> {
    let s = load(&state, &auth, id).await?;
    let ctx = WorkflowCtx::load(&state).await?;
    let usage = Usage::load(&state).await?;
    let mut out = Vec::new();
    for st in usage.stacks_of(&s) {
        if !stack_readable(&state, &auth, st).await? {
            continue;
        }
        let a = ctx.artifact(st);
        out.push(SourceWorkflow {
            id: st.id,
            name: st.name.clone(),
            kind: a.kind,
            platform: a.platform,
            source_id: s.id,
            target: a.target,
            status: a.status,
            git_config: st.git.as_ref().map(super::stacks::git_config_json).unwrap_or(Value::Null),
            creation_date: st.created_at,
            last_sync_date: st.updated_at,
        });
    }
    Ok(Json(out))
}

/// Background checks of sources with an interval (from the stack auto-update job).
pub async fn check_tick(state: &AppState) {
    static LAST: Mutex<Option<HashMap<i64, Instant>>> = Mutex::new(None);
    let Ok(sources) = state.store().git_sources().await else { return };
    let now_i = Instant::now();
    for s in sources {
        let Some(every) = g::parse_interval(&s.interval) else { continue };
        {
            let mut guard = LAST.lock().unwrap_or_else(|e| e.into_inner());
            let map = guard.get_or_insert_with(HashMap::new);
            if map.get(&s.id).is_some_and(|t| now_i.duration_since(*t) < Duration::from_secs(every)) {
                continue;
            }
            map.insert(s.id, now_i);
        }
        if let Err(e) = check_stored(state, &s).await {
            tracing::warn!(source = s.id, error = %e.details, "GitOps source check failed to run");
        }
    }
}

// --- workflows --------------------------------------------------------------------------

async fn stack_readable(state: &AppState, auth: &Auth, s: &StackRecord) -> ApiResult<bool> {
    let env = state.store().environment(s.environment_id).await?;
    let acc = super::stacks::env_access(state, auth, &env).await?;
    Ok(acc.allows(Permission::ResourceRead) && super::stacks::stack_visible(state, auth, &acc, s).await?)
}

/// Sources and snapshots, for computing workflow phases.
struct WorkflowCtx {
    sources: Vec<GitSource>,
    env_status: HashMap<i64, i64>,
}

fn phase(status: &str, error: &str) -> Phase {
    Phase { status: status.into(), error: error.into() }
}

impl WorkflowCtx {
    async fn load(state: &AppState) -> ApiResult<Self> {
        ensure_sources(state).await?;
        let sources = state.store().git_sources().await?;
        let env_status = state.store().snapshots().await?.into_iter().map(|s| (s.environment_id, s.status)).collect();
        Ok(Self { sources, env_status })
    }

    fn source_of(&self, s: &StackRecord) -> Option<&GitSource> {
        let key = normalize_url(&s.git.as_ref()?.url);
        self.sources.iter().find(|src| normalize_url(&src.url) == key)
    }

    fn artifact(&self, s: &StackRecord) -> Artifact {
        use super::stacks::status as st;
        let git = s.git.clone().unwrap_or_default();
        let source = self.source_of(s);
        let source_phase = if super::stacks::auto_update_failing(s.id) {
            phase("error", "The last automatic update failed")
        } else {
            source.map(|src| phase(&src.status, &src.status_error)).unwrap_or_else(|| phase("unknown", ""))
        };
        let artifact_phase = match s.status {
            st::ACTIVE => phase("healthy", ""),
            st::DEPLOYING => phase("syncing", ""),
            st::ERROR => phase("error", &s.status_message),
            st::INACTIVE => phase("paused", ""),
            _ => phase("unknown", ""),
        };
        let target_phase = match self.env_status.get(&s.environment_id) {
            Some(1) => phase("healthy", ""),
            Some(_) => phase("error", "The environment is unreachable"),
            None => phase("unknown", ""),
        };
        let status = WorkflowStatus { source: source_phase, artifact: artifact_phase, target: target_phase };
        let file_status = phase(&status.source.status, &status.source.error);
        Artifact {
            id: s.id,
            name: s.name.clone(),
            kind: "stack".into(),
            platform: match s.stack_type {
                1 => "dockerSwarm",
                3 => "kubernetes",
                _ => "dockerStandalone",
            }
            .into(),
            target: Target {
                endpoint_id: s.environment_id,
                namespace: s.namespace.clone().unwrap_or_default(),
                edge_group_ids: vec![],
                resolved_endpoint_ids: vec![s.environment_id],
            },
            files: vec![ArtifactFile {
                source_id: source.map(|src| src.id).unwrap_or(0),
                path: git.config_file_path.clone(),
                path_status: file_status.status.clone(),
                path_error: file_status.error.clone(),
                reference: git.reference.clone(),
                ref_status: file_status.status,
                ref_error: file_status.error,
                hash: git.commit.clone(),
            }],
            auto_update: Some(super::stacks::git_auto_update_json(&git, s.webhook.as_deref())),
            status,
            creation_date: s.created_at,
            last_sync_date: s.updated_at,
        }
    }

    fn workflow(&self, s: &StackRecord) -> Workflow {
        let a = self.artifact(s);
        Workflow {
            id: s.id,
            name: s.name.clone(),
            status: a.status.clone(),
            creation_date: a.creation_date,
            last_sync_date: a.last_sync_date,
            artifacts: vec![a],
        }
    }
}

async fn visible_workflows(state: &AppState, auth: &Auth) -> ApiResult<(WorkflowCtx, Vec<StackRecord>)> {
    let ctx = WorkflowCtx::load(state).await?;
    let mut out = Vec::new();
    for s in state.store().stacks().await? {
        if s.git.is_some() && stack_readable(state, auth, &s).await? {
            out.push(s);
        }
    }
    Ok((ctx, out))
}

/// `GET /api/gitops/workflows` (`search`, `status`, `type`, `platform`, `endpointIds`,
/// `sort`, `order`, `start`, `limit`).
pub async fn list_workflows(
    State(state): State<AppState>,
    auth: Auth,
    Query(q): Q,
) -> ApiResult<(HeaderMap, Json<Vec<Workflow>>)> {
    let (ctx, stacks) = visible_workflows(&state, &auth).await?;
    let mut items: Vec<Workflow> = stacks.iter().map(|s| ctx.workflow(s)).collect();
    if let Some(st) = filter_values(&q, "status") {
        items.retain(|w| st.contains(&w.status.overall().to_owned()));
    }
    if let Some(t) = filter_values(&q, "type") {
        items.retain(|w| w.artifacts.iter().any(|a| t.contains(&a.kind.to_lowercase())));
    }
    if let Some(p) = filter_values(&q, "platform") {
        items.retain(|w| w.artifacts.iter().any(|a| p.contains(&a.platform.to_lowercase())));
    }
    if let Some(e) = filter_values(&q, "endpointIds") {
        let ids: Vec<i64> = e.iter().filter_map(|v| v.parse().ok()).collect();
        items.retain(|w| w.artifacts.iter().any(|a| ids.contains(&a.target.endpoint_id)));
    }
    let (h, items) = page(
        items,
        &q,
        |w| w.name.clone(),
        |w, k| match k {
            "status" => w.status.overall().to_owned(),
            "lastSyncDate" => format!("{:020}", w.last_sync_date),
            "creationDate" => format!("{:020}", w.creation_date),
            _ => w.name.to_lowercase(),
        },
    );
    Ok((h, Json(items)))
}

/// `GET /api/gitops/workflows/summary`.
pub async fn workflows_summary(State(state): State<AppState>, auth: Auth) -> ApiResult<Json<StatusSummary>> {
    let (ctx, stacks) = visible_workflows(&state, &auth).await?;
    let mut sum = StatusSummary::default();
    for s in &stacks {
        sum.add(ctx.workflow(s).status.overall());
    }
    Ok(Json(sum))
}

/// `GET /api/gitops/workflows/{id}`.
pub async fn get_workflow(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<Json<Workflow>> {
    let s = state.store().stack(id).await?;
    if s.git.is_none() || !stack_readable(&state, &auth, &s).await? {
        return Err(ApiError::not_found("Workflow not found"));
    }
    Ok(Json(WorkflowCtx::load(&state).await?.workflow(&s)))
}

// --- file preview -----------------------------------------------------------------------

/// `POST /api/gitops/repo/file/preview`: `{FileContent}` of `targetFile` at `reference`.
pub async fn preview(State(state): State<AppState>, auth: Auth, body: Bytes) -> ApiResult<Json<Value>> {
    let p: FilePreview = parse(&body)?;
    g::validate_path(&p.targetfile).map_err(|e| ApiError::bad_request(e.to_string()))?;
    let remote = if p.sourceid > 0 {
        let s = load(&state, &auth, p.sourceid).await?;
        Remote { reference: p.reference.trim().to_owned(), ..remote_of(&state, &s).await? }
    } else {
        Remote {
            url: p.repository.trim().to_owned(),
            reference: p.reference.trim().to_owned(),
            credentials: (!p.password.is_empty())
                .then(|| Credentials { username: p.username.trim().to_owned(), password: p.password }),
            skip_tls_verify: p.tlsskipverify,
        }
    };
    g::validate_url(&remote.url).map_err(|e| ApiError::bad_request(e.to_string()))?;
    let base = state.config().data.join("gitops");
    tokio::fs::create_dir_all(&base).await.map_err(ApiError::internal)?;
    let tmp = tempfile::Builder::new().prefix("preview-").tempdir_in(&base).map_err(ApiError::internal)?;
    let repo = tmp.path().join("repo");
    g::clone(&remote, &repo, CHECK_TIMEOUT)
        .await
        .map_err(|e| ApiError::bad_request(format!("Unable to clone the repository: {e}")))?;
    let file = repo.join(&p.targetfile);
    let inside = match (std::fs::canonicalize(&repo), std::fs::canonicalize(&file)) {
        (Ok(r), Ok(f)) => f.starts_with(&r) && f.is_file(),
        _ => false,
    };
    if !inside {
        return Err(ApiError::not_found(format!("{} not found in the repository", p.targetfile)));
    }
    let meta = tokio::fs::metadata(&file).await.map_err(ApiError::internal)?;
    if meta.len() > PREVIEW_MAX {
        return Err(ApiError::bad_request("The file is larger than 1 MiB"));
    }
    let content = tokio::fs::read(&file).await.map_err(ApiError::internal)?;
    let text = String::from_utf8(content).map_err(|_| ApiError::bad_request("The file is not text"))?;
    Ok(Json(json!({"FileContent": text})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_compare_normalised() {
        let n = normalize_url;
        assert_eq!(n("HTTPS://GitHub.com/Org/App.git/"), n("https://github.com/Org/App"));
        assert_ne!(n("https://github.com/org/app"), n("https://github.com/Org/app"), "paths stay case-sensitive");
        assert_eq!(n("git@github.com:org/app.git"), "git@github.com:org/app");
    }
}
