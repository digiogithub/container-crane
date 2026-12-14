//! Git-backed stacks: create from a repository, redeploy, webhooks and auto-update.
//!
//! The repository is cloned into `<stack dir>/repo`; the stack's entry point is
//! `repo/<path>`. Redeploys without a request user (webhook, auto-update) act with the
//! permissions of the user who last deployed the stack, so a push cannot deploy what
//! that user could not.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use crane_compat::stacks::{AutoUpdatePayload, Stack, StackCreateRepository, StackGitUpdate};
use crane_core::model::Environment;
use crane_core::rbac::Permission;
use crane_docker::compose::{Action, project_name};
use crane_store::{GitConfig, NewStack, StackRecord};
use serde_json::{Value, json};

use super::super::auth::Auth;
use super::super::error::{ApiError, ApiResult, parse_body};
use super::{
    COMPOSE, EndpointQuery, KUBERNETES, SWARM, busy, check_swarm, dir, docker_env, dto, env_vars, kube_apply, load,
    require, spawn_operation, status, stored_manifest, valid_namespace, write_env_file,
};
use crate::git::{self as g, Credentials, Remote};
use crate::state::AppState;

pub const REPO_PREFIX: &str = "repo/";
const GIT_TIMEOUT: Duration = Duration::from_secs(300);

/// `GitConfig` as the compatible read model shows it (no password).
pub fn config_json(c: &GitConfig) -> Value {
    json!({
        "URL": c.url,
        "ReferenceName": c.reference,
        "ConfigFilePath": c.config_file_path,
        "ConfigHash": c.commit,
        "TLSSkipVerify": c.skip_tls_verify,
        "Authentication": if c.password_secret.is_some() {
            json!({"Username": c.username, "Password": ""})
        } else {
            Value::Null
        },
    })
}

pub fn auto_update_json(c: &GitConfig, webhook: Option<&str>) -> Value {
    json!({
        "Interval": c.auto_update_interval_text,
        "Webhook": webhook.unwrap_or_default(),
        "ForcePullImage": c.force_pull_image,
        "ForceUpdate": false,
    })
}

pub(crate) fn git_err(e: g::GitError) -> ApiError {
    match e {
        g::GitError::Spawn(_) | g::GitError::Timeout(_) => {
            ApiError::new(StatusCode::BAD_GATEWAY, "Unable to fetch the repository", e.to_string())
        }
        g::GitError::Failed { .. } => {
            ApiError::new(StatusCode::BAD_REQUEST, "Unable to fetch the repository", e.to_string())
        }
        _ => ApiError::bad_request(e.to_string()),
    }
}

pub(crate) fn valid_webhook(w: &str) -> bool {
    uuid::Uuid::parse_str(w).is_ok()
}

/// Applies auto-update settings to `cfg`; returns the webhook to store.
fn apply_auto_update(
    cfg: &mut GitConfig,
    au: Option<&AutoUpdatePayload>,
    current: Option<String>,
) -> ApiResult<Option<String>> {
    let Some(au) = au else { return Ok(current) };
    let interval = au.interval.trim();
    cfg.auto_update_interval = if interval.is_empty() {
        None
    } else {
        Some(
            g::parse_interval(interval)
                .ok_or_else(|| ApiError::bad_request("Invalid interval (e.g. 5m, 1h; at least 1m)"))?,
        )
    };
    cfg.auto_update_interval_text = if interval.is_empty() { String::new() } else { interval.to_owned() };
    cfg.force_pull_image = au.forcepullimage;
    let hook = au.webhook.trim();
    if hook.is_empty() {
        return Ok(None);
    }
    if !valid_webhook(hook) {
        return Err(ApiError::bad_request("Webhook must be a UUID"));
    }
    Ok(Some(hook.to_ascii_lowercase()))
}

async fn remote_of(state: &AppState, c: &GitConfig) -> ApiResult<Remote> {
    let credentials = match c.password_secret {
        Some(sid) => {
            let pw = state.secrets().decrypt(&state.store().secret(sid).await?).map_err(ApiError::internal)?;
            Some(Credentials {
                username: c.username.clone(),
                password: String::from_utf8(pw).map_err(ApiError::internal)?,
            })
        }
        None => None,
    };
    Ok(Remote { url: c.url.clone(), reference: c.reference.clone(), credentials, skip_tls_verify: c.skip_tls_verify })
}

/// Clones the repository of `s` and checks the entry file stays inside it (a symlink
/// must not expose files of the server). Returns the new commit.
async fn fetch(state: &AppState, stack_id: i64, c: &GitConfig) -> ApiResult<String> {
    fetch_into(state, &dir(state, stack_id), c).await
}

/// Clones the repository of `c` into `<d>/repo` and checks that its file stays inside.
pub(crate) async fn fetch_into(state: &AppState, d: &std::path::Path, c: &GitConfig) -> ApiResult<String> {
    let remote = remote_of(state, c).await?;
    tokio::fs::create_dir_all(d).await.map_err(ApiError::internal)?;
    let repo = d.join("repo");
    let commit = g::clone(&remote, &repo, GIT_TIMEOUT).await.map_err(git_err)?;
    let file = repo.join(&c.config_file_path);
    let inside = match (std::fs::canonicalize(&repo), std::fs::canonicalize(&file)) {
        (Ok(r), Ok(f)) => f.starts_with(&r) && f.is_file(),
        _ => false,
    };
    if !inside {
        return Err(ApiError::bad_request(format!("{} not found in the repository", c.config_file_path)));
    }
    Ok(commit)
}

/// Security settings against the compose file fetched for a stack.
async fn check_repo_compose(state: &AppState, auth: &Auth, env: &Environment, id: i64, c: &GitConfig) -> ApiResult<()> {
    let file = dir(state, id).join("repo").join(&c.config_file_path);
    let content = tokio::fs::read_to_string(&file).await.map_err(|e| ApiError::bad_request(e.to_string()))?;
    super::check_compose_stack(state, auth, env, Some(&content)).await
}

/// Stores the password (if any) and builds the config.
async fn new_config(state: &AppState, p: &StackCreateRepository, path: &str) -> ApiResult<GitConfig> {
    g::validate_url(p.repositoryurl.trim()).map_err(git_err)?;
    g::validate_path(path).map_err(git_err)?;
    if !p.additionalfiles.is_empty() {
        return Err(ApiError::bad_request("AdditionalFiles are not supported yet"));
    }
    let password_secret = if p.repositoryauthentication {
        if p.repositorypassword.is_empty() {
            return Err(ApiError::bad_request("RepositoryPassword is required with authentication"));
        }
        let ct = state.secrets().encrypt(p.repositorypassword.as_bytes()).map_err(ApiError::internal)?;
        Some(state.store().put_secret("git_password", &ct).await?)
    } else {
        None
    };
    Ok(GitConfig {
        url: p.repositoryurl.trim().to_owned(),
        reference: p.repositoryreferencename.trim().to_owned(),
        config_file_path: path.to_owned(),
        username: if p.repositoryauthentication { p.repositoryusername.clone() } else { String::new() },
        password_secret,
        skip_tls_verify: p.tlsskipverify,
        commit: String::new(),
        auto_update_interval: None,
        auto_update_interval_text: String::new(),
        force_pull_image: false,
    })
}

async fn create_repository(
    state: AppState,
    auth: Auth,
    endpoint_id: i64,
    p: StackCreateRepository,
    kind: i64,
) -> ApiResult<Json<Stack>> {
    let env = if kind != KUBERNETES {
        docker_env(&state, endpoint_id).await?
    } else {
        let env = state.store().environment(endpoint_id).await?;
        if !env.kind.is_kubernetes() {
            return Err(ApiError::bad_request("Not a Kubernetes environment"));
        }
        env
    };
    require(&state, &auth, &env, Permission::StackDeploy).await?;
    let name = [&p.name, &p.stackname].into_iter().find(|n| !n.is_empty()).cloned().unwrap_or_default();
    project_name(&name)
        .map_err(|_| ApiError::bad_request("Invalid stack name (lowercase letters, digits, - and _)"))?;
    let default_path = if kind != KUBERNETES { "docker-compose.yml" } else { "" };
    let swarm = check_swarm(&state, &env, kind, p.swarmid.as_deref()).await?;
    let path = [&p.composefile, &p.manifestfile, &p.repositoryfilepath]
        .into_iter()
        .find(|f| !f.trim().is_empty())
        .map(|f| f.trim().to_owned())
        .unwrap_or_else(|| default_path.into());
    if path.is_empty() {
        return Err(ApiError::bad_request("ManifestFile is required"));
    }
    let vars = env_vars(&p.env)?;
    let namespace = if kind == KUBERNETES {
        let ns = p.namespace.clone().filter(|n| !n.is_empty()).unwrap_or_else(|| "default".into());
        if !valid_namespace(&ns) {
            return Err(ApiError::bad_request("Invalid namespace"));
        }
        Some(ns)
    } else {
        None
    };
    // Validate everything before touching the store.
    apply_auto_update(&mut GitConfig::default(), p.autoupdate.as_ref(), None)?;
    g::validate_url(p.repositoryurl.trim()).map_err(git_err)?;
    g::validate_path(&path).map_err(git_err)?;

    let mut cfg = new_config(&state, &p, &path).await?;
    let webhook = apply_auto_update(&mut cfg, p.autoupdate.as_ref(), None)?;
    let rec = match state
        .store()
        .create_stack(NewStack {
            id: None,
            name: name.to_lowercase(),
            stack_type: kind,
            environment_id: env.id,
            entry_point: format!("{REPO_PREFIX}{path}"),
            env: vars.clone(),
            namespace,
            swarm_id: swarm,
            created_by: auth.user.username.clone(),
        })
        .await
    {
        Ok(r) => r,
        Err(e) => {
            if let Some(sid) = cfg.password_secret {
                let _ = state.store().delete_secret(sid).await;
            }
            return Err(e.into());
        }
    };
    let result = async {
        super::claim_stack(&state, &auth, &env, &rec).await?;
        cfg.commit = fetch(&state, rec.id, &cfg).await?;
        if kind != KUBERNETES {
            check_repo_compose(&state, &auth, &env, rec.id, &cfg).await?;
        }
        state.store().set_stack_git(rec.id, Some(&cfg), webhook.as_deref()).await?;
        write_env_file(&state, rec.id, &vars).await?;
        let rec = state.store().stack(rec.id).await?;
        if kind == KUBERNETES {
            let yaml = stored_manifest(&state, &rec).await?;
            kube_apply(&state, &auth, &rec, &env, "", &yaml, false).await?;
            state.store().set_stack_status(rec.id, status::ACTIVE, "").await?;
        }
        Ok::<_, ApiError>(rec)
    }
    .await;
    let rec = match result {
        Ok(r) => r,
        Err(e) => {
            let _ = tokio::fs::remove_dir_all(dir(&state, rec.id)).await;
            let _ = state.store().delete_stack(rec.id).await;
            if let Some(sid) = cfg.password_secret {
                let _ = state.store().delete_secret(sid).await;
            }
            return Err(e);
        }
    };
    if kind == KUBERNETES {
        return Ok(Json(dto(&state, &state.store().stack(rec.id).await?)));
    }
    state.try_lock_stack(rec.id);
    let out = dto(&state, &rec);
    spawn_operation(state, rec, env, Action::Up { pull: cfg.force_pull_image }, status::ACTIVE);
    Ok(Json(out))
}

/// `POST /api/stacks/create/standalone/repository?endpointId=`.
pub async fn create_repository_standalone(
    State(state): State<AppState>,
    auth: Auth,
    Query(q): Query<EndpointQuery>,
    body: Bytes,
) -> ApiResult<Json<Stack>> {
    let id = q.endpoint_id.ok_or_else(|| ApiError::bad_request("endpointId is required"))?;
    create_repository(state, auth, id, parse_body(&body)?, COMPOSE).await
}

/// `POST /api/stacks/create/kubernetes/repository?endpointId=`.
pub async fn create_repository_kubernetes(
    State(state): State<AppState>,
    auth: Auth,
    Query(q): Query<EndpointQuery>,
    body: Bytes,
) -> ApiResult<Json<Stack>> {
    let id = q.endpoint_id.ok_or_else(|| ApiError::bad_request("endpointId is required"))?;
    create_repository(state, auth, id, parse_body(&body)?, KUBERNETES).await
}

pub(super) async fn create_legacy_repository(
    state: AppState,
    auth: Auth,
    endpoint_id: i64,
    kind: i64,
    body: &[u8],
) -> ApiResult<Json<Stack>> {
    create_repository(state, auth, endpoint_id, parse_body(body)?, kind).await
}

/// Merges git setting changes into `cfg` (reference, credentials, TLS, auto-update).
/// Returns the webhook and a secret made obsolete by the change.
async fn merge_settings(
    state: &AppState,
    s: &StackRecord,
    cfg: &mut GitConfig,
    p: &StackGitUpdate,
) -> ApiResult<(Option<String>, Option<i64>)> {
    if let Some(r) = &p.repositoryreferencename {
        cfg.reference = r.trim().to_owned();
    }
    if let Some(v) = p.tlsskipverify {
        cfg.skip_tls_verify = v;
    }
    let mut obsolete = None;
    match p.repositoryauthentication {
        Some(false) => {
            obsolete = cfg.password_secret.take();
            cfg.username.clear();
        }
        Some(true) => {
            if let Some(u) = &p.repositoryusername {
                cfg.username = u.clone();
            }
            match p.repositorypassword.as_deref().filter(|pw| !pw.is_empty()) {
                Some(pw) => {
                    let ct = state.secrets().encrypt(pw.as_bytes()).map_err(ApiError::internal)?;
                    obsolete = cfg.password_secret.replace(state.store().put_secret("git_password", &ct).await?);
                }
                None if cfg.password_secret.is_none() => {
                    return Err(ApiError::bad_request("RepositoryPassword is required with authentication"));
                }
                None => {}
            }
        }
        None => {}
    }
    let webhook = apply_auto_update(cfg, p.autoupdate.as_ref(), s.webhook.clone())?;
    Ok((webhook, obsolete))
}

/// Pulls the repository and redeploys. The stack must be locked by the caller; it is
/// unlocked here (compose: when the background operation finishes).
/// What a redeploy changes.
struct Redeploy {
    cfg: GitConfig,
    webhook: Option<String>,
    vars: Option<Vec<crane_store::EnvVar>>,
    prune: bool,
    pull: bool,
}

async fn redeploy(
    state: &AppState,
    auth: &Auth,
    s: &StackRecord,
    env: &Environment,
    r: Redeploy,
) -> ApiResult<StackRecord> {
    let Redeploy { cfg, webhook, vars, prune, pull } = r;
    let result = async {
        let old_yaml = if s.stack_type == KUBERNETES {
            stored_manifest(state, s).await.unwrap_or_default()
        } else {
            String::new()
        };
        let mut cfg = cfg;
        cfg.commit = fetch(state, s.id, &cfg).await?;
        if s.stack_type != KUBERNETES {
            check_repo_compose(state, auth, env, s.id, &cfg).await?;
        }
        state.store().set_stack_git(s.id, Some(&cfg), webhook.as_deref()).await?;
        let vars = vars.unwrap_or_else(|| s.env.clone());
        write_env_file(state, s.id, &vars).await?;
        state.store().update_stack_env(s.id, &vars, &auth.user.username).await?;
        let rec = state.store().stack(s.id).await?;
        if s.stack_type == KUBERNETES {
            let new_yaml = stored_manifest(state, &rec).await?;
            kube_apply(state, auth, &rec, env, &old_yaml, &new_yaml, prune).await?;
            state.store().set_stack_status(s.id, status::ACTIVE, "").await?;
        } else {
            state.store().set_stack_status(s.id, status::DEPLOYING, "").await?;
        }
        Ok::<_, ApiError>((state.store().stack(s.id).await?, cfg.force_pull_image))
    }
    .await;
    match result {
        Ok((rec, force_pull)) if rec.stack_type != KUBERNETES => {
            let action = super::up_action(rec.stack_type, pull || force_pull, prune);
            spawn_operation(state.clone(), rec.clone(), env.clone(), action, status::ACTIVE);
            Ok(rec)
        }
        Ok((rec, _)) => {
            state.unlock_stack(s.id);
            Ok(rec)
        }
        Err(e) => {
            state.unlock_stack(s.id);
            let _ = state.store().set_stack_status(s.id, status::ERROR, &e.to_string()).await;
            Err(e)
        }
    }
}

fn git_of(s: &StackRecord) -> ApiResult<GitConfig> {
    s.git.clone().ok_or_else(|| ApiError::bad_request("This stack is not deployed from git"))
}

/// `PUT /api/stacks/{id}/git/redeploy`: pull and redeploy, optionally with new
/// reference, credentials and environment.
pub async fn git_redeploy(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<Json<Stack>> {
    let p: StackGitUpdate = parse_body(&body)?;
    let (s, env) = load(&state, &auth, id, Permission::StackDeploy).await?;
    let mut cfg = git_of(&s)?;
    let vars = p.env.as_ref().map(|e| env_vars(e)).transpose()?;
    if !state.try_lock_stack(id) {
        return Err(busy());
    }
    let (webhook, obsolete) = match merge_settings(&state, &s, &mut cfg, &p).await {
        Ok(v) => v,
        Err(e) => {
            state.unlock_stack(id);
            return Err(e);
        }
    };
    let rec = redeploy(
        &state,
        &auth,
        &s,
        &env,
        Redeploy { cfg, webhook, vars, prune: p.prune, pull: p.pullimage || p.repullimageandredeploy },
    )
    .await?;
    if let Some(sid) = obsolete {
        let _ = state.store().delete_secret(sid).await;
    }
    Ok(Json(dto(&state, &rec)))
}

/// `POST /api/stacks/{id}/git`: change git settings without redeploying.
pub async fn git_update(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<Json<Stack>> {
    let p: StackGitUpdate = parse_body(&body)?;
    let (s, _) = load(&state, &auth, id, Permission::StackDeploy).await?;
    let mut cfg = git_of(&s)?;
    let (webhook, obsolete) = merge_settings(&state, &s, &mut cfg, &p).await?;
    if let Some(e) = &p.env {
        state.store().update_stack_env(id, &env_vars(e)?, &auth.user.username).await?;
    }
    state.store().set_stack_git(id, Some(&cfg), webhook.as_deref()).await?;
    if let Some(sid) = obsolete {
        let _ = state.store().delete_secret(sid).await;
    }
    Ok(Json(dto(&state, &state.store().stack(id).await?)))
}

/// The user whose permissions an unattended redeploy uses.
async fn deployer(state: &AppState, s: &StackRecord) -> ApiResult<Auth> {
    let who = if s.updated_by.is_empty() { &s.created_by } else { &s.updated_by };
    let auth = Auth::on_behalf_of(state, who).await?;
    let env = state.store().environment(s.environment_id).await?;
    require(state, &auth, &env, Permission::StackDeploy).await?;
    Ok(auth)
}

/// `POST /api/stacks/webhooks/{id}` (unauthenticated: the UUID is the secret): pull
/// the repository and redeploy.
pub async fn webhook(State(state): State<AppState>, Path(hook): Path<String>) -> ApiResult<StatusCode> {
    if !valid_webhook(&hook) {
        return Err(ApiError::not_found("No stack for this webhook"));
    }
    let s = state
        .store()
        .stack_by_webhook(&hook.to_ascii_lowercase())
        .await
        .map_err(|_| ApiError::not_found("No stack for this webhook"))?;
    if s.git.is_none() {
        return super::file_webhook(state, s).await;
    }
    let cfg = git_of(&s)?;
    let auth = deployer(&state, &s).await?;
    let env = state.store().environment(s.environment_id).await?;
    if !state.try_lock_stack(s.id) {
        return Err(busy());
    }
    tracing::info!(stack = s.id, "webhook redeploy");
    let webhook = s.webhook.clone();
    redeploy(&state, &auth, &s, &env, Redeploy { cfg, webhook, vars: None, prune: false, pull: false }).await?;
    Ok(StatusCode::NO_CONTENT)
}

static LAST_CHECK: Mutex<Option<HashMap<i64, Instant>>> = Mutex::new(None);

/// One pass of the auto-update job: redeploys git stacks whose remote moved.
pub async fn auto_update_tick(state: &AppState) {
    let Ok(stacks) = state.store().stacks().await else { return };
    let now = Instant::now();
    for s in stacks {
        let Some(cfg) = s.git.clone() else { continue };
        let Some(interval) = cfg.auto_update_interval else { continue };
        {
            let mut guard = LAST_CHECK.lock().unwrap_or_else(|e| e.into_inner());
            let map = guard.get_or_insert_with(HashMap::new);
            if map.get(&s.id).is_some_and(|t| now.duration_since(*t) < Duration::from_secs(interval)) {
                continue;
            }
            map.insert(s.id, now);
        }
        let Ok(remote) = remote_of(state, &cfg).await else { continue };
        let scratch = dir(state, s.id).join(".git-scratch-poll");
        let head = match g::remote_head(&remote, &scratch, Duration::from_secs(60)).await {
            Ok(h) => h,
            Err(e) => {
                tracing::warn!(stack = s.id, error = %e, "auto-update check failed");
                auto_update_failed(state, &s, &format!("Checking the repository failed: {e}")).await;
                continue;
            }
        };
        if head == cfg.commit {
            auto_update_ok(s.id);
            continue;
        }
        let (auth, env) = match (deployer(state, &s).await, state.store().environment(s.environment_id).await) {
            (Ok(a), Ok(e)) => (a, e),
            _ => {
                tracing::warn!(stack = s.id, "auto-update skipped: the deploying user lacks access");
                auto_update_failed(state, &s, "The user who deployed the stack no longer has access to it").await;
                continue;
            }
        };
        if !state.try_lock_stack(s.id) {
            continue;
        }
        tracing::info!(stack = s.id, from = %cfg.commit, to = %head, "auto-update redeploy");
        let webhook = s.webhook.clone();
        match redeploy(state, &auth, &s, &env, Redeploy { cfg, webhook, vars: None, prune: false, pull: false }).await {
            // A failing deployment itself is notified by the operation (stack.deploy_failed).
            Ok(_) => auto_update_ok(s.id),
            Err(e) => {
                tracing::warn!(stack = s.id, error = %e, "auto-update redeploy failed");
                auto_update_failed(state, &s, &format!("Redeploying failed: {e}")).await;
            }
        }
    }
}

/// Stacks whose last auto-update failed, so a failure repeating on every check is
/// notified once (until a check succeeds again).
static FAILING: Mutex<Option<HashSet<i64>>> = Mutex::new(None);

/// Whether the last automatic update check of stack `id` failed.
pub fn auto_update_failing(id: i64) -> bool {
    FAILING.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|s| s.contains(&id))
}

fn auto_update_ok(id: i64) {
    if let Some(set) = FAILING.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        set.remove(&id);
    }
}

async fn auto_update_failed(state: &AppState, s: &StackRecord, message: &str) {
    let first = FAILING.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashSet::new).insert(s.id);
    if !first {
        return;
    }
    use crate::notify::{self, kinds};
    let mut n = notify::new(
        crane_store::NotificationLevel::Warning,
        kinds::STACK_AUTO_UPDATE_FAILED,
        format!("Automatic update of stack {} failed", s.name),
    );
    n.message = message.to_owned();
    n.environment_id = Some(s.environment_id);
    n.link = Some(format!("/stacks/{}", s.id));
    notify::notify(state, n).await;
}

/// `POST /api/stacks/create/swarm/repository?endpointId=`.
pub async fn create_repository_swarm(
    State(state): State<AppState>,
    auth: Auth,
    Query(q): Query<EndpointQuery>,
    body: Bytes,
) -> ApiResult<Json<Stack>> {
    let id = q.endpoint_id.ok_or_else(|| ApiError::bad_request("endpointId is required"))?;
    create_repository(state, auth, id, parse_body(&body)?, SWARM).await
}
