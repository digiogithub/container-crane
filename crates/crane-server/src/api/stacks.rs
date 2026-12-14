//! Compose stacks (ADR 0012) behind the compatible `/api/stacks` endpoints.
//!
//! Create/update/redeploy are asynchronous like the reference product since 2.41: the
//! response carries `Status = 3` (deploying) and a concurrent operation on the same
//! stack gets 409.

use std::path::PathBuf;
use std::time::Duration;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use crane_compat::stacks::{Pair, Stack, StackCreateString, StackCreateUrl, StackFile, StackUpdate};
use crane_core::model::{Environment, EnvironmentKind};
use crane_core::rbac::{Access, Permission, Target, effective_access};
use crane_docker::compose::{Action, Compose, project_name};
use crane_docker::engine::EngineAddr;
use crane_store::{EnvVar, NewStack, StackRecord};
use serde::Deserialize;

use super::auth::Auth;
use super::error::{ApiError, ApiResult, parse_body};
use crate::state::AppState;

const SWARM: i64 = 1;
const COMPOSE: i64 = 2;
const KUBERNETES: i64 = 3;

/// The deploy action of a Docker stack: compose `up`, or Swarm `stack deploy`.
fn up_action(stack_type: i64, pull: bool, prune: bool) -> Action {
    if stack_type == SWARM { Action::SwarmDeploy { pull, prune } } else { Action::Up { pull } }
}

/// The ID of the Swarm the environment manages (Swarm stacks need a manager node).
async fn swarm_id(state: &AppState, env: &Environment) -> ApiResult<String> {
    let (client, addr) = state.engine(env).await.map_err(|e| ApiError::bad_request(e.to_string()))?;
    let info = super::ownership::inspect(&client, &addr, "/info").await.unwrap_or_default();
    if info.pointer("/Swarm/ControlAvailable").and_then(serde_json::Value::as_bool) != Some(true) {
        return Err(ApiError::bad_request("Swarm stacks need an environment that is a Swarm manager"));
    }
    Ok(info.pointer("/Swarm/Cluster/ID").and_then(serde_json::Value::as_str).unwrap_or_default().to_owned())
}

/// Checks a Swarm stack's target and returns the Swarm ID to store (`None` for compose).
async fn check_swarm(state: &AppState, env: &Environment, kind: i64, given: Option<&str>) -> ApiResult<Option<String>> {
    if kind != SWARM {
        return Ok(None);
    }
    let id = swarm_id(state, env).await?;
    if let Some(g) = given.filter(|g| !g.is_empty())
        && !id.is_empty()
        && g != id
    {
        return Err(ApiError::bad_request("SwarmID does not match the environment's Swarm"));
    }
    Ok(Some(id))
}
const ENTRY: &str = "docker-compose.yml";
const MANIFEST: &str = "manifest.yml";

pub(crate) mod status {
    pub const ACTIVE: i64 = 1;
    pub const INACTIVE: i64 = 2;
    pub const DEPLOYING: i64 = 3;
    pub const ERROR: i64 = 4;
}

fn dir(state: &AppState, id: i64) -> PathBuf {
    state.config().data.join("compose").join(id.to_string())
}

fn dto(state: &AppState, s: &StackRecord) -> Stack {
    Stack {
        id: s.id,
        name: s.name.clone(),
        kind: s.stack_type,
        endpoint_id: s.environment_id,
        swarm_id: s.swarm_id.clone().unwrap_or_default(),
        entry_point: s.entry_point.strip_prefix(git::REPO_PREFIX).unwrap_or(&s.entry_point).to_owned(),
        env: s.env.iter().map(|e| Pair { name: e.name.clone(), value: e.value.clone() }).collect(),
        status: s.status,
        project_path: dir(state, s.id).display().to_string(),
        creation_date: s.created_at,
        created_by: s.created_by.clone(),
        update_date: s.updated_at,
        updated_by: s.updated_by.clone(),
        namespace: s.namespace.clone().unwrap_or_default(),
        resource_control: None,
        git_config: s.git.as_ref().map(git::config_json),
        auto_update: s.git.as_ref().map(|g| git::auto_update_json(g, s.webhook.as_deref())),
        webhook: s.webhook.clone().unwrap_or_default(),
    }
}

#[derive(Debug, Deserialize)]
pub struct EndpointQuery {
    #[serde(rename = "endpointId")]
    endpoint_id: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct LegacyQuery {
    #[serde(rename = "endpointId")]
    endpoint_id: i64,
    #[serde(rename = "type")]
    kind: i64,
    method: String,
}

pub(crate) async fn env_access(state: &AppState, auth: &Auth, env: &Environment) -> ApiResult<Access> {
    let b = state.store().role_bindings_for(auth.user.id, &auth.principal.teams).await?;
    Ok(effective_access(&auth.principal, Target { environment: env.id, group: env.group_id }, &b))
}

async fn require(state: &AppState, auth: &Auth, env: &Environment, p: Permission) -> ApiResult<()> {
    let a = env_access(state, auth, env).await?;
    if !a.has_any() {
        return Err(ApiError::forbidden("No access to this environment"));
    }
    if !a.allows(p) {
        return Err(ApiError::forbidden(format!("Missing permission {}", p.as_str())));
    }
    Ok(())
}

fn env_vars(pairs: &[Pair]) -> ApiResult<Vec<EnvVar>> {
    pairs
        .iter()
        .map(|p| {
            let valid_name = !p.name.is_empty()
                && p.name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                && !p.name.starts_with(|c: char| c.is_ascii_digit());
            if !valid_name || p.value.contains(['\n', '\r']) {
                return Err(ApiError::bad_request(format!("Invalid environment variable {:?}", p.name)));
            }
            Ok(EnvVar { name: p.name.clone(), value: p.value.clone() })
        })
        .collect()
}

async fn write_files(state: &AppState, id: i64, content: &str, env: &[EnvVar]) -> ApiResult<()> {
    let d = dir(state, id);
    tokio::fs::create_dir_all(&d).await.map_err(ApiError::internal)?;
    tokio::fs::write(d.join(ENTRY), content).await.map_err(ApiError::internal)?;
    write_env_file(state, id, env).await
}

async fn write_env_file(state: &AppState, id: i64, env: &[EnvVar]) -> ApiResult<()> {
    let d = dir(state, id);
    tokio::fs::create_dir_all(&d).await.map_err(ApiError::internal)?;
    let env_text: String = env.iter().map(|e| format!("{}={}\n", e.name, e.value)).collect();
    tokio::fs::write(d.join("stack.env"), env_text).await.map_err(ApiError::internal)?;
    Ok(())
}

fn compose(state: &AppState) -> Compose {
    Compose {
        docker_bin: state.config().docker_bin.clone(),
        timeout: Duration::from_secs(state.config().compose_timeout),
    }
}

async fn run(state: &AppState, stack: &StackRecord, env: &Environment, action: Action) -> Result<String, String> {
    let project = project_name(&stack.name).map_err(|e| e.to_string())?;
    let d = dir(state, stack.id);
    // Credentials the stack's deployer may use on this environment.
    let who = if stack.updated_by.is_empty() { &stack.created_by } else { &stack.updated_by };
    let deployer = Auth::on_behalf_of(state, who).await.ok();
    let user = match &deployer {
        Some(a) => super::registries::RegistryUser::User(a),
        None => super::registries::RegistryUser::Nobody,
    };
    let registries = super::registries::auths_for(state, env, user).await.map_err(|e| e.to_string())?;
    // Agents need signed, pinned requests (edge agents also a tunnel) the CLI cannot
    // make: relay through us.
    let (addr, tls, _relay) = if matches!(env.kind, EnvironmentKind::DockerAgent | EnvironmentKind::DockerEdgeAgent) {
        let (client, target) = state.engine(env).await.map_err(|e| e.to_string())?;
        let relay = crate::relay::Relay::start(client, target).await.map_err(|e| format!("engine relay: {e}"))?;
        (relay.addr(), None, Some(relay))
    } else {
        let addr = EngineAddr::parse(&env.url).map_err(|e| e.to_string())?;
        (addr, state.engine_tls(env).await.map_err(|e| e.to_string())?, None)
    };
    let creds = crane_docker::compose::Credentials { tls: tls.as_ref(), registries: &registries };
    let action = match (stack.stack_type, action) {
        (SWARM, Action::Up { pull }) => Action::SwarmDeploy { pull, prune: false },
        (SWARM, Action::Stop | Action::Down) => Action::SwarmRemove,
        (_, a) => a,
    };
    let out = compose(state)
        .run(&addr, &creds, &d, &project, &d.join(&stack.entry_point), Some(&d.join("stack.env")), action)
        .await
        .map_err(|e| e.to_string())?;
    if action == Action::SwarmRemove {
        wait_swarm_removed(state, env, &project).await;
    }
    Ok(out)
}

/// `docker stack rm` returns before the swarm has removed the stack's networks and task
/// containers; deploying again meanwhile fails with "network not found". Waits (up to a
/// minute) until both are gone.
async fn wait_swarm_removed(state: &AppState, env: &Environment, project: &str) {
    let filter = format!("{{\"label\":[\"com.docker.stack.namespace={project}\"]}}");
    let q: String = url::form_urlencoded::byte_serialize(filter.as_bytes()).collect();
    for _ in 0..120 {
        let networks = crate::jobs::docker_get(state, env, &format!("/networks?filters={q}")).await;
        let containers = crate::jobs::docker_get(state, env, &format!("/containers/json?all=1&filters={q}")).await;
        let empty = |r: &anyhow::Result<serde_json::Value>| {
            r.as_ref().map(|v| v.as_array().is_none_or(|a| a.is_empty())).unwrap_or(true)
        };
        if empty(&networks) && empty(&containers) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    tracing::warn!(project, "swarm stack resources still present a minute after stack rm");
}

fn tail(s: &str) -> String {
    let start = s.len().saturating_sub(2000);
    let start = (start..s.len()).find(|i| s.is_char_boundary(*i)).unwrap_or(s.len());
    s[start..].to_owned()
}

/// Runs `action` in the background, updating the stack status when done.
fn spawn_operation(state: AppState, stack: StackRecord, env: Environment, action: Action, ok_status: i64) {
    tokio::spawn(async move {
        let result = run(&state, &stack, &env, action).await;
        let (st, msg) = match result {
            Ok(_) => (ok_status, String::new()),
            Err(e) => {
                tracing::warn!(stack = stack.id, error = %e, "stack operation failed");
                notify_failure(&state, &stack, action, &e).await;
                (status::ERROR, tail(&e))
            }
        };
        if let Err(e) = state.store().set_stack_status(stack.id, st, &msg).await {
            tracing::warn!(stack = stack.id, error = %e, "updating stack status failed");
        }
        state.unlock_stack(stack.id);
    });
}

/// Notifies the users of the stack's environment that a background operation failed.
async fn notify_failure(state: &AppState, stack: &StackRecord, action: Action, error: &str) {
    use crate::notify::{self, kinds};
    let what = match action {
        Action::Up { .. } | Action::SwarmDeploy { .. } => "failed to deploy",
        Action::Stop => "failed to stop",
        Action::Down | Action::SwarmRemove => "failed to be removed",
    };
    let mut n = notify::new(
        crane_store::NotificationLevel::Error,
        kinds::STACK_DEPLOY_FAILED,
        format!("Stack {} {what}", stack.name),
    );
    n.message = tail(error);
    n.environment_id = Some(stack.environment_id);
    n.link = Some(format!("/stacks/{}", stack.id));
    notify::notify(state, n).await;
}

async fn docker_env(state: &AppState, id: i64) -> ApiResult<Environment> {
    let env = state.store().environment(id).await?;
    if !env.kind.is_docker() {
        return Err(ApiError::bad_request("Compose stacks need a Docker environment"));
    }
    Ok(env)
}

/// Security settings for regular users (stack management, compose content).
pub(crate) async fn check_compose_stack(
    state: &AppState,
    auth: &Auth,
    env: &Environment,
    compose: Option<&str>,
) -> ApiResult<()> {
    let acc = env_access(state, auth, env).await?;
    super::security::check_stack(state, &acc, env.id, compose).await
}

async fn create_compose(
    state: AppState,
    auth: Auth,
    endpoint_id: i64,
    p: StackCreateString,
    kind: i64,
) -> ApiResult<Json<Stack>> {
    let env = docker_env(&state, endpoint_id).await?;
    require(&state, &auth, &env, Permission::StackDeploy).await?;
    check_compose_stack(&state, &auth, &env, Some(&p.stackfilecontent)).await?;
    let swarm = check_swarm(&state, &env, kind, p.swarmid.as_deref()).await?;
    let webhook = webhook_arg(p.webhook.as_deref())?;
    let name = if p.name.is_empty() { p.stackname.clone() } else { p.name.clone() };
    project_name(&name)
        .map_err(|_| ApiError::bad_request("Invalid stack name (lowercase letters, digits, - and _)"))?;
    if p.stackfilecontent.trim().is_empty() {
        return Err(ApiError::bad_request("StackFileContent is required"));
    }
    let vars = env_vars(&p.env)?;
    let rec = state
        .store()
        .create_stack(NewStack {
            id: None,
            name: name.to_lowercase(),
            stack_type: kind,
            environment_id: env.id,
            entry_point: ENTRY.into(),
            env: vars.clone(),
            namespace: None,
            swarm_id: swarm,
            created_by: auth.user.username.clone(),
        })
        .await?;
    claim_stack(&state, &auth, &env, &rec).await?;
    if let Err(e) = write_files(&state, rec.id, &p.stackfilecontent, &vars).await {
        let _ = state.store().delete_stack(rec.id).await;
        return Err(e);
    }
    if let Some(w) = &webhook
        && let Err(e) = state.store().set_stack_git(rec.id, None, Some(w)).await
    {
        let _ = state.store().delete_stack(rec.id).await;
        return Err(e.into());
    }
    let rec = state.store().stack(rec.id).await?;
    state.try_lock_stack(rec.id);
    let out = dto(&state, &rec);
    spawn_operation(state, rec, env, Action::Up { pull: false }, status::ACTIVE);
    Ok(Json(out))
}

/// `POST /api/stacks/create/standalone/string?endpointId=`.
pub async fn create_standalone_string(
    State(state): State<AppState>,
    auth: Auth,
    Query(q): Query<EndpointQuery>,
    body: Bytes,
) -> ApiResult<Json<Stack>> {
    let id = q.endpoint_id.ok_or_else(|| ApiError::bad_request("endpointId is required"))?;
    create_compose(state, auth, id, parse_body(&body)?, COMPOSE).await
}

/// `POST /api/stacks/create/standalone/file?endpointId=`: multipart with `Name`, `Env`
/// (JSON array of `{name, value}`) and the compose file in part `file`.
pub async fn create_standalone_file(
    State(state): State<AppState>,
    auth: Auth,
    Query(q): Query<EndpointQuery>,
    form: axum::extract::Multipart,
) -> ApiResult<Json<Stack>> {
    create_from_file(state, auth, q, form, COMPOSE).await
}

/// `POST /api/stacks/create/swarm/file?endpointId=`: as the standalone variant, plus
/// an optional `SwarmID` part.
pub async fn create_swarm_file(
    State(state): State<AppState>,
    auth: Auth,
    Query(q): Query<EndpointQuery>,
    form: axum::extract::Multipart,
) -> ApiResult<Json<Stack>> {
    create_from_file(state, auth, q, form, SWARM).await
}

/// `POST /api/stacks/create/swarm/string?endpointId=` (`SwarmID` optional: checked
/// against the environment's Swarm when given).
pub async fn create_swarm_string(
    State(state): State<AppState>,
    auth: Auth,
    Query(q): Query<EndpointQuery>,
    body: Bytes,
) -> ApiResult<Json<Stack>> {
    let id = q.endpoint_id.ok_or_else(|| ApiError::bad_request("endpointId is required"))?;
    create_compose(state, auth, id, parse_body(&body)?, SWARM).await
}

async fn create_from_file(
    state: AppState,
    auth: Auth,
    q: EndpointQuery,
    mut form: axum::extract::Multipart,
    kind: i64,
) -> ApiResult<Json<Stack>> {
    let id = q.endpoint_id.ok_or_else(|| ApiError::bad_request("endpointId is required"))?;
    let mut p = StackCreateString {
        webhook: None,
        name: String::new(),
        stackname: String::new(),
        stackfilecontent: String::new(),
        env: vec![],
        swarmid: None,
        namespace: None,
    };
    while let Some(field) = form.next_field().await.map_err(|e| ApiError::bad_request(e.body_text()))? {
        let name = field.name().unwrap_or_default().to_ascii_lowercase();
        let value = field.text().await.map_err(|e| ApiError::bad_request(e.body_text()))?;
        match name.as_str() {
            "name" => p.name = value.trim().to_owned(),
            "env" if !value.trim().is_empty() => {
                p.env = serde_json::from_str(&value)
                    .map_err(|_| ApiError::bad_request("Env must be a JSON array of {name, value}"))?;
            }
            "file" => p.stackfilecontent = value,
            "swarmid" => p.swarmid = Some(value.trim().to_owned()),
            _ => {}
        }
    }
    if p.stackfilecontent.trim().is_empty() {
        return Err(ApiError::bad_request("The stack file (part \"file\") is required"));
    }
    create_compose(state, auth, id, p, kind).await
}

/// Legacy `POST /api/stacks?type=&method=&endpointId=` (removed upstream in 2.27, still
/// used by older CI actions). Only compose stacks from a string for now.
pub async fn create_legacy(
    State(state): State<AppState>,
    auth: Auth,
    Query(q): Query<LegacyQuery>,
    body: Bytes,
) -> ApiResult<Json<Stack>> {
    match (q.kind, q.method.as_str()) {
        (COMPOSE | SWARM, "string") => create_compose(state, auth, q.endpoint_id, parse_body(&body)?, q.kind).await,
        (KUBERNETES, "string") => create_kubernetes(state, auth, q.endpoint_id, parse_body(&body)?).await,
        (SWARM | COMPOSE | KUBERNETES, "repository") => {
            git::create_legacy_repository(state, auth, q.endpoint_id, q.kind, &body).await
        }
        _ => Err(ApiError::bad_request(
            "Only method=string or method=repository with type=2 (compose) or type=3 (kubernetes) is supported yet",
        )),
    }
}

/// `GET /api/stacks`: stacks of the environments the caller can see.
pub async fn list(State(state): State<AppState>, auth: Auth) -> ApiResult<Json<Vec<Stack>>> {
    let mut out = Vec::new();
    for s in state.store().stacks().await? {
        let env = state.store().environment(s.environment_id).await?;
        let acc = env_access(&state, &auth, &env).await?;
        if acc.allows(Permission::ResourceRead) && stack_visible(&state, &auth, &acc, &s).await? {
            out.push(with_control(&state, dto(&state, &s)).await?);
        }
    }
    Ok(Json(out))
}

/// Adds the stack's resource control, as the compatible API serves it.
async fn with_control(state: &AppState, mut out: Stack) -> ApiResult<Stack> {
    let rid = super::ownership::stack_resource_id(out.endpoint_id, &out.name);
    let rc = state.store().resource_control_for(crane_core::ownership::kind::STACK, &rid).await?;
    out.resource_control = rc.map(|rc| serde_json::json!(crane_compat::ownership::ResourceControl::from(&rc)));
    Ok(out)
}

async fn load(state: &AppState, auth: &Auth, id: i64, p: Permission) -> ApiResult<(StackRecord, Environment)> {
    let s = state.store().stack(id).await?;
    let env = state.store().environment(s.environment_id).await?;
    require(state, auth, &env, p).await?;
    if !stack_visible(state, auth, &env_access(state, auth, &env).await?, &s).await? {
        return Err(ApiError::forbidden("Access denied to resource"));
    }
    Ok((s, env))
}

/// Ownership of stacks (ADR 0007): ownership-restricted roles see the stacks whose
/// control grants them access (their own, their teams', public ones).
pub(crate) async fn stack_visible(state: &AppState, auth: &Auth, acc: &Access, s: &StackRecord) -> ApiResult<bool> {
    if !acc.ownership_restricted || acc.admin {
        return Ok(true);
    }
    let rid = super::ownership::stack_resource_id(s.environment_id, &s.name);
    let rc = state.store().resource_control_for(crane_core::ownership::kind::STACK, &rid).await?;
    Ok(rc.is_some_and(|rc| rc.allows(&auth.principal)))
}

/// Makes a stack created by an ownership-restricted caller private to them.
pub(crate) async fn claim_stack(state: &AppState, auth: &Auth, env: &Environment, s: &StackRecord) -> ApiResult<()> {
    let acc = env_access(state, auth, env).await?;
    if acc.ownership_restricted && !acc.admin {
        let rid = super::ownership::stack_resource_id(env.id, &s.name);
        super::ownership::own(state, auth, crane_core::ownership::kind::STACK, &rid).await;
    }
    Ok(())
}

/// `GET /api/stacks/{id}`.
pub async fn get(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<Json<Stack>> {
    let (s, _) = load(&state, &auth, id, Permission::ResourceRead).await?;
    Ok(Json(with_control(&state, dto(&state, &s)).await?))
}

/// `PUT /api/stacks/{id}/associate?endpointId=&swarmId=&orphanedRunning=` (admin).
/// The reference moves a stack whose environment was deleted onto another one. Here a
/// stack is deleted with its environment (and the importer skips stacks whose
/// environment is gone), so no stack is ever orphaned: an existing stack is a 400.
pub async fn associate(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    Query(q): Query<std::collections::BTreeMap<String, String>>,
) -> ApiResult<StatusCode> {
    auth.require_admin()?;
    if q.get("endpointId").and_then(|v| v.parse::<i64>().ok()).is_none() {
        return Err(ApiError::bad_request("Invalid query parameter: endpointId"));
    }
    state.store().stack(id).await?;
    Err(ApiError::bad_request("The stack is not orphaned: stacks are removed with their environment"))
}

/// `GET /api/stacks/{id}/file`.
pub async fn file(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<Json<StackFile>> {
    let (s, _) = load(&state, &auth, id, Permission::ResourceRead).await?;
    let content = tokio::fs::read_to_string(dir(&state, s.id).join(&s.entry_point))
        .await
        .map_err(|_| ApiError::not_found("Stack file not found"))?;
    Ok(Json(StackFile { stack_file_content: content }))
}

fn busy() -> ApiError {
    ApiError::conflict("An operation is already in progress for this stack")
}

/// `PUT /api/stacks/{id}?endpointId=`: update file/env and redeploy.
pub async fn update(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<Json<Stack>> {
    let p: StackUpdate = parse_body(&body)?;
    let (s, env) = load(&state, &auth, id, Permission::StackDeploy).await?;
    if !state.try_lock_stack(id) {
        return Err(busy());
    }
    if s.git.is_some() && p.stackfilecontent.as_deref().is_some_and(|c| !c.trim().is_empty()) {
        state.unlock_stack(id);
        return Err(ApiError::bad_request("This stack is deployed from git: change the repository and redeploy"));
    }
    if s.stack_type == KUBERNETES {
        let r = kube_update(&state, &auth, &s, &env, &p).await;
        state.unlock_stack(id);
        r?;
        return Ok(Json(dto(&state, &state.store().stack(id).await?)));
    }
    let result = async {
        let vars = match &p.env {
            Some(e) => env_vars(e)?,
            None => s.env.clone(),
        };
        if s.git.is_some() {
            if p.webhook.is_some() {
                return Err(ApiError::bad_request("The webhook of a git stack is part of its AutoUpdate settings"));
            }
            write_env_file(&state, id, &vars).await?;
        } else {
            if p.webhook.is_some() {
                let w = webhook_arg(p.webhook.as_deref())?;
                state.store().set_stack_git(id, None, w.as_deref()).await?;
            }
            let content = match &p.stackfilecontent {
                Some(c) if !c.trim().is_empty() => c.clone(),
                _ => {
                    tokio::fs::read_to_string(dir(&state, id).join(&s.entry_point)).await.map_err(ApiError::internal)?
                }
            };
            check_compose_stack(&state, &auth, &env, Some(&content)).await?;
            write_files(&state, id, &content, &vars).await?;
        }
        state.store().update_stack_env(id, &vars, &auth.user.username).await?;
        state.store().set_stack_status(id, status::DEPLOYING, "").await?;
        Ok::<_, ApiError>(())
    }
    .await;
    if let Err(e) = result {
        state.unlock_stack(id);
        return Err(e);
    }
    let rec = state.store().stack(id).await?;
    let out = dto(&state, &rec);
    let action = up_action(rec.stack_type, p.pullimage || p.repullimageandredeploy, p.prune);
    spawn_operation(state, rec, env, action, status::ACTIVE);
    Ok(Json(out))
}

/// Validates an optional stack webhook: `None`/`""` → none, otherwise a UUID (lowercased).
fn webhook_arg(w: Option<&str>) -> ApiResult<Option<String>> {
    match w.map(str::trim) {
        None | Some("") => Ok(None),
        Some(w) if git::valid_webhook(w) => Ok(Some(w.to_ascii_lowercase())),
        Some(_) => Err(ApiError::bad_request("Webhook must be a UUID")),
    }
}

/// Webhook of a compose or Swarm stack stored as a file: re-pull the images and redeploy
/// the stored file with the permissions of the user who last deployed it.
pub(crate) async fn file_webhook(state: AppState, s: StackRecord) -> ApiResult<StatusCode> {
    if s.stack_type == KUBERNETES {
        return Err(ApiError::not_found("No stack for this webhook"));
    }
    let who = if s.updated_by.is_empty() { &s.created_by } else { &s.updated_by };
    let auth = Auth::on_behalf_of(&state, who).await?;
    let env = state.store().environment(s.environment_id).await?;
    require(&state, &auth, &env, Permission::StackDeploy).await?;
    let content =
        tokio::fs::read_to_string(dir(&state, s.id).join(&s.entry_point)).await.map_err(ApiError::internal)?;
    check_compose_stack(&state, &auth, &env, Some(&content)).await?;
    if !state.try_lock_stack(s.id) {
        return Err(busy());
    }
    if let Err(e) = state.store().set_stack_status(s.id, status::DEPLOYING, "").await {
        state.unlock_stack(s.id);
        return Err(e.into());
    }
    tracing::info!(stack = s.id, "webhook redeploy");
    let action = up_action(s.stack_type, true, false);
    spawn_operation(state, s, env, action, status::ACTIVE);
    Ok(StatusCode::ACCEPTED)
}

async fn start_stop(state: AppState, auth: Auth, id: i64, start: bool) -> ApiResult<Json<Stack>> {
    let (s, env) = load(&state, &auth, id, Permission::StackDeploy).await?;
    if s.stack_type == KUBERNETES {
        return Err(ApiError::bad_request("Kubernetes stacks cannot be started or stopped"));
    }
    if !state.try_lock_stack(id) {
        return Err(busy());
    }
    state.store().set_stack_status(id, status::DEPLOYING, "").await?;
    let rec = state.store().stack(s.id).await?;
    let out = dto(&state, &rec);
    let (action, ok) =
        if start { (Action::Up { pull: false }, status::ACTIVE) } else { (Action::Stop, status::INACTIVE) };
    spawn_operation(state, rec, env, action, ok);
    Ok(Json(out))
}

/// `POST /api/stacks/{id}/start`.
pub async fn start(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<Json<Stack>> {
    start_stop(state, auth, id, true).await
}

/// `POST /api/stacks/{id}/stop`.
pub async fn stop(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<Json<Stack>> {
    start_stop(state, auth, id, false).await
}

/// `DELETE /api/stacks/{id}`: `compose down`, then remove files and record.
pub async fn delete(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    let (s, env) = load(&state, &auth, id, Permission::Delete).await?;
    if s.stack_type != KUBERNETES {
        check_compose_stack(&state, &auth, &env, None).await?;
    }
    if !state.try_lock_stack(id) {
        return Err(busy());
    }
    if s.stack_type == KUBERNETES {
        let r = kube_delete(&state, &auth, &s, &env).await;
        state.unlock_stack(id);
        r?;
    } else {
        let r = run(&state, &s, &env, Action::Down).await;
        state.unlock_stack(id);
        if let Err(e) = r {
            return Err(ApiError::new(StatusCode::BAD_GATEWAY, "Unable to remove the stack", tail(&e)));
        }
    }
    let _ = tokio::fs::remove_dir_all(dir(&state, id)).await;
    state.store().delete_stack(id).await?;
    let rid = super::ownership::stack_resource_id(s.environment_id, &s.name);
    let _ = state.store().delete_resource_control_for(crane_core::ownership::kind::STACK, &rid).await;
    if let Some(sid) = s.git.as_ref().and_then(|g| g.password_secret) {
        let _ = state.store().delete_secret(sid).await;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[path = "stacks_git.rs"]
pub(crate) mod git;
#[path = "stacks_migrate.rs"]
mod migrate;
pub use git::{
    auto_update_failing, auto_update_json as git_auto_update_json, auto_update_tick, config_json as git_config_json,
    create_repository_kubernetes, create_repository_standalone, create_repository_swarm, git_redeploy, git_update,
    webhook,
};
pub use migrate::migrate;

// ---------------------------------------------------------------------------------
// Kubernetes manifest stacks (server-side apply, synchronous like the reference).

use crane_kube::apply::{ApplyError, ManifestObject};
use kube::discovery::ApiResource;

fn apply_err(e: ApplyError) -> ApiError {
    match e {
        ApplyError::Invalid { .. } => ApiError::bad_request(format!("Invalid manifest: {e}")),
        ApplyError::Kube { .. } => {
            ApiError::new(StatusCode::BAD_REQUEST, "Kubernetes refused the manifest", e.to_string())
        }
    }
}

async fn kube_client(state: &AppState, env: &Environment) -> ApiResult<kube::Client> {
    state.kube_client(env).await.map_err(|e| {
        ApiError::new(StatusCode::BAD_GATEWAY, "Unable to reach the Kubernetes environment", e.to_string())
    })
}

type Resolved = Vec<(ApiResource, Option<String>)>;

/// Parses and resolves a manifest, enforcing namespace access for restricted users.
async fn kube_plan(
    state: &AppState,
    auth: &Auth,
    env: &Environment,
    client: &kube::Client,
    yaml: &str,
    namespace: &str,
) -> ApiResult<(Vec<ManifestObject>, Resolved)> {
    let objects = crane_kube::apply::parse(yaml).map_err(apply_err)?;
    let resolved = crane_kube::apply::resolve(client, &objects, namespace).await.map_err(apply_err)?;
    let acc = env_access(state, auth, env).await?;
    if !acc.admin && acc.namespace_restricted {
        let mut allowed = state.store().namespaces_for(env.id, auth.user.id, &auth.principal.teams).await?;
        allowed.insert("default".to_owned());
        for (o, (_, ns)) in objects.iter().zip(&resolved) {
            match ns {
                None => {
                    return Err(ApiError::forbidden(format!(
                        "{} {} is cluster-scoped; only environment administrators may deploy it",
                        o.target.kind, o.target.name
                    )));
                }
                Some(ns) if !allowed.contains(ns) => {
                    return Err(ApiError::forbidden(format!("No access to namespace {ns}")));
                }
                Some(_) => {}
            }
        }
    }
    Ok((objects, resolved))
}

pub(crate) fn valid_namespace(ns: &str) -> bool {
    crane_kube::exec::valid_name(ns, 63) && !ns.contains('.')
}

async fn create_kubernetes(
    state: AppState,
    auth: Auth,
    endpoint_id: i64,
    p: StackCreateString,
) -> ApiResult<Json<Stack>> {
    let env = state.store().environment(endpoint_id).await?;
    if !env.kind.is_kubernetes() {
        return Err(ApiError::bad_request("Not a Kubernetes environment"));
    }
    require(&state, &auth, &env, Permission::StackDeploy).await?;
    if webhook_arg(p.webhook.as_deref())?.is_some() {
        return Err(ApiError::bad_request("Webhooks are offered for compose and Swarm stacks only"));
    }
    let name = if p.stackname.is_empty() { p.name.clone() } else { p.stackname.clone() };
    project_name(&name)
        .map_err(|_| ApiError::bad_request("Invalid stack name (lowercase letters, digits, - and _)"))?;
    let namespace = p.namespace.clone().filter(|n| !n.is_empty()).unwrap_or_else(|| "default".into());
    if !valid_namespace(&namespace) {
        return Err(ApiError::bad_request("Invalid namespace"));
    }
    let client = kube_client(&state, &env).await?;
    let (objects, resolved) = kube_plan(&state, &auth, &env, &client, &p.stackfilecontent, &namespace).await?;
    let rec = state
        .store()
        .create_stack(NewStack {
            id: None,
            name: name.to_lowercase(),
            stack_type: KUBERNETES,
            environment_id: env.id,
            entry_point: MANIFEST.into(),
            env: vec![],
            namespace: Some(namespace),
            swarm_id: None,
            created_by: auth.user.username.clone(),
        })
        .await?;
    claim_stack(&state, &auth, &env, &rec).await?;
    let result = async {
        let d = dir(&state, rec.id);
        tokio::fs::create_dir_all(&d).await.map_err(ApiError::internal)?;
        tokio::fs::write(d.join(MANIFEST), &p.stackfilecontent).await.map_err(ApiError::internal)?;
        crane_kube::apply::apply(&client, &objects, &resolved, &rec.name).await.map_err(apply_err)
    }
    .await;
    if let Err(e) = result {
        let _ = tokio::fs::remove_dir_all(dir(&state, rec.id)).await;
        let _ = state.store().delete_stack(rec.id).await;
        return Err(e);
    }
    state.store().set_stack_status(rec.id, status::ACTIVE, "").await?;
    Ok(Json(dto(&state, &state.store().stack(rec.id).await?)))
}

/// `POST /api/stacks/create/kubernetes/string?endpointId=`.
pub async fn create_kubernetes_string(
    State(state): State<AppState>,
    auth: Auth,
    Query(q): Query<EndpointQuery>,
    body: Bytes,
) -> ApiResult<Json<Stack>> {
    let id = q.endpoint_id.ok_or_else(|| ApiError::bad_request("endpointId is required"))?;
    create_kubernetes(state, auth, id, parse_body(&body)?).await
}

/// Largest manifest downloaded by `create/kubernetes/url`.
const MAX_URL_MANIFEST: usize = 5 << 20;

/// Downloads a manifest over http(s) with a size cap and a timeout.
async fn fetch_manifest(state: &AppState, url: &str) -> ApiResult<String> {
    let u = reqwest::Url::parse(url).map_err(|_| ApiError::bad_request("ManifestURL is not a valid URL"))?;
    if !matches!(u.scheme(), "http" | "https") {
        return Err(ApiError::bad_request("ManifestURL must be an http or https URL"));
    }
    let bad = |d: String| ApiError::new(StatusCode::BAD_REQUEST, "Unable to download the manifest", d);
    let mut res = state.http().get(u).timeout(Duration::from_secs(30)).send().await.map_err(|e| bad(e.to_string()))?;
    if !res.status().is_success() {
        return Err(bad(res.status().to_string()));
    }
    if res.content_length().is_some_and(|l| l > MAX_URL_MANIFEST as u64) {
        return Err(bad("the manifest is larger than 5 MiB".into()));
    }
    let mut buf = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(|e| bad(e.to_string()))? {
        if buf.len() + chunk.len() > MAX_URL_MANIFEST {
            return Err(bad("the manifest is larger than 5 MiB".into()));
        }
        buf.extend_from_slice(&chunk);
    }
    String::from_utf8(buf).map_err(|_| bad("the manifest is not UTF-8 text".into()))
}

/// `POST /api/stacks/create/kubernetes/url?endpointId=`
/// `{"StackName", "Namespace", "ManifestURL", "ComposeFormat"}`: downloads the manifest,
/// then deploys it like `create/kubernetes/string`. Compose files are not supported.
pub async fn create_kubernetes_url(
    State(state): State<AppState>,
    auth: Auth,
    Query(q): Query<EndpointQuery>,
    body: Bytes,
) -> ApiResult<Json<Stack>> {
    let id = q.endpoint_id.ok_or_else(|| ApiError::bad_request("endpointId is required"))?;
    let p: StackCreateUrl = parse_body(&body)?;
    if p.composeformat {
        return Err(ApiError::bad_request("Compose files cannot be deployed to Kubernetes; use a manifest"));
    }
    // Authorise before fetching anything on the caller's behalf.
    let env = state.store().environment(id).await?;
    if !env.kind.is_kubernetes() {
        return Err(ApiError::bad_request("Not a Kubernetes environment"));
    }
    require(&state, &auth, &env, Permission::StackDeploy).await?;
    let yaml = fetch_manifest(&state, p.manifesturl.trim()).await?;
    crane_kube::apply::parse(&yaml).map_err(apply_err)?;
    let create = StackCreateString {
        webhook: None,
        name: String::new(),
        stackname: p.stackname,
        stackfilecontent: yaml,
        env: vec![],
        swarmid: None,
        namespace: p.namespace,
    };
    create_kubernetes(state, auth, id, create).await
}

async fn stored_manifest(state: &AppState, s: &StackRecord) -> ApiResult<String> {
    tokio::fs::read_to_string(dir(state, s.id).join(&s.entry_point)).await.map_err(ApiError::internal)
}

async fn kube_update(
    state: &AppState,
    auth: &Auth,
    s: &StackRecord,
    env: &Environment,
    p: &StackUpdate,
) -> ApiResult<()> {
    let old_yaml = stored_manifest(state, s).await?;
    let new_yaml = p.stackfilecontent.clone().filter(|c| !c.trim().is_empty()).unwrap_or_else(|| old_yaml.clone());
    kube_apply(state, auth, s, env, &old_yaml, &new_yaml, p.prune).await?;
    if s.git.is_none() {
        tokio::fs::write(dir(state, s.id).join(&s.entry_point), &new_yaml).await.map_err(ApiError::internal)?;
    }
    state.store().update_stack_env(s.id, &[], &auth.user.username).await?;
    state.store().set_stack_status(s.id, status::ACTIVE, "").await?;
    Ok(())
}

/// Applies `new_yaml`; with `prune`, deletes objects only `old_yaml` had.
async fn kube_apply(
    state: &AppState,
    auth: &Auth,
    s: &StackRecord,
    env: &Environment,
    old_yaml: &str,
    new_yaml: &str,
    prune: bool,
) -> ApiResult<()> {
    let namespace = s.namespace.clone().unwrap_or_else(|| "default".into());
    let client = kube_client(state, env).await?;
    let (objects, resolved) = kube_plan(state, auth, env, &client, new_yaml, &namespace).await?;
    crane_kube::apply::apply(&client, &objects, &resolved, &s.name).await.map_err(apply_err)?;
    if prune {
        // Delete objects the previous manifest had and the new one does not.
        if let Ok(old) = crane_kube::apply::parse(old_yaml) {
            let gone: Vec<ManifestObject> = old
                .into_iter()
                .filter(|o| {
                    !objects.iter().any(|n| {
                        n.target.kind == o.target.kind
                            && n.target.name == o.target.name
                            && n.target.api_version == o.target.api_version
                    })
                })
                .collect();
            if !gone.is_empty() {
                let r = crane_kube::apply::resolve(&client, &gone, &namespace).await.map_err(apply_err)?;
                crane_kube::apply::delete(&client, &gone, &r).await.map_err(apply_err)?;
            }
        }
    }
    Ok(())
}

async fn kube_delete(state: &AppState, auth: &Auth, s: &StackRecord, env: &Environment) -> ApiResult<()> {
    let namespace = s.namespace.clone().unwrap_or_else(|| "default".into());
    let client = kube_client(state, env).await?;
    let yaml = stored_manifest(state, s).await?;
    let (objects, resolved) = kube_plan(state, auth, env, &client, &yaml, &namespace).await?;
    crane_kube::apply::delete(&client, &objects, &resolved).await.map_err(apply_err)
}

/// `DELETE /api/stacks/name/{name}?endpointId=`: removes the stack of that name on the
/// environment.
pub async fn delete_by_name(
    State(state): State<AppState>,
    auth: Auth,
    Path(name): Path<String>,
    Query(q): Query<EndpointQuery>,
) -> ApiResult<StatusCode> {
    let env = q.endpoint_id.ok_or_else(|| ApiError::bad_request("endpointId is required"))?;
    let s = state
        .store()
        .stacks()
        .await?
        .into_iter()
        .find(|s| s.environment_id == env && s.name == name)
        .ok_or_else(|| ApiError::not_found("No stack of that name on this environment"))?;
    delete(State(state), auth, Path(s.id)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_var_validation() {
        let ok = [Pair { name: "DB_URL".into(), value: "postgres://x".into() }];
        assert!(env_vars(&ok).is_ok());
        for bad in ["", "1A", "A-B", "A B"] {
            assert!(env_vars(&[Pair { name: bad.into(), value: "v".into() }]).is_err(), "{bad}");
        }
        assert!(env_vars(&[Pair { name: "A".into(), value: "x\ny".into() }]).is_err());
    }

    #[test]
    fn tail_is_char_safe() {
        let s = "é".repeat(1500);
        assert!(tail(&s).len() <= 2001);
    }
}
