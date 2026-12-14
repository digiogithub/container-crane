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
use crane_compat::stacks::{Pair, Stack, StackCreateString, StackFile, StackUpdate};
use crane_core::model::{Environment, EnvironmentKind};
use crane_core::rbac::{Access, Permission, Target, effective_access};
use crane_docker::compose::{Action, Compose, project_name};
use crane_docker::engine::EngineAddr;
use crane_store::{EnvVar, NewStack, StackRecord};
use serde::Deserialize;

use super::auth::Auth;
use super::error::{ApiError, ApiResult, parse_body};
use crate::state::AppState;

const COMPOSE: i64 = 2;
const ENTRY: &str = "docker-compose.yml";

mod status {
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
        entry_point: s.entry_point.clone(),
        env: s.env.iter().map(|e| Pair { name: e.name.clone(), value: e.value.clone() }).collect(),
        status: s.status,
        project_path: dir(state, s.id).display().to_string(),
        creation_date: s.created_at,
        created_by: s.created_by.clone(),
        update_date: s.updated_at,
        updated_by: s.updated_by.clone(),
        namespace: s.namespace.clone().unwrap_or_default(),
        resource_control: None,
        git_config: None,
        auto_update: None,
        webhook: String::new(),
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

async fn env_access(state: &AppState, auth: &Auth, env: &Environment) -> ApiResult<Access> {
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
    let addr = EngineAddr::parse(&env.url).map_err(|e| e.to_string())?;
    let project = project_name(&stack.name).map_err(|e| e.to_string())?;
    let tls = state.engine_tls(env).await.map_err(|e| e.to_string())?;
    let d = dir(state, stack.id);
    compose(state)
        .run(&addr, tls.as_ref(), &d, &project, &d.join(ENTRY), Some(&d.join("stack.env")), action)
        .await
        .map_err(|e| e.to_string())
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
                (status::ERROR, tail(&e))
            }
        };
        if let Err(e) = state.store().set_stack_status(stack.id, st, &msg).await {
            tracing::warn!(stack = stack.id, error = %e, "updating stack status failed");
        }
        state.unlock_stack(stack.id);
    });
}

async fn docker_env(state: &AppState, id: i64) -> ApiResult<Environment> {
    let env = state.store().environment(id).await?;
    if env.kind != EnvironmentKind::Docker {
        return Err(ApiError::bad_request("Compose stacks need a Docker environment"));
    }
    Ok(env)
}

async fn create_compose(state: AppState, auth: Auth, endpoint_id: i64, p: StackCreateString) -> ApiResult<Json<Stack>> {
    let env = docker_env(&state, endpoint_id).await?;
    require(&state, &auth, &env, Permission::StackDeploy).await?;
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
            stack_type: COMPOSE,
            environment_id: env.id,
            entry_point: ENTRY.into(),
            env: vars.clone(),
            namespace: None,
            swarm_id: None,
            created_by: auth.user.username.clone(),
        })
        .await?;
    if let Err(e) = write_files(&state, rec.id, &p.stackfilecontent, &vars).await {
        let _ = state.store().delete_stack(rec.id).await;
        return Err(e);
    }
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
    create_compose(state, auth, id, parse_body(&body)?).await
}

/// Legacy `POST /api/stacks?type=&method=&endpointId=` (removed upstream in 2.27, still
/// used by older CI actions). Only compose stacks from a string for now.
pub async fn create_legacy(
    State(state): State<AppState>,
    auth: Auth,
    Query(q): Query<LegacyQuery>,
    body: Bytes,
) -> ApiResult<Json<Stack>> {
    if q.kind != COMPOSE || q.method != "string" {
        return Err(ApiError::bad_request("Only type=2 (compose) with method=string is supported yet"));
    }
    create_compose(state, auth, q.endpoint_id, parse_body(&body)?).await
}

/// `GET /api/stacks`: stacks of the environments the caller can see.
pub async fn list(State(state): State<AppState>, auth: Auth) -> ApiResult<Json<Vec<Stack>>> {
    let mut out = Vec::new();
    for s in state.store().stacks().await? {
        let env = state.store().environment(s.environment_id).await?;
        if env_access(&state, &auth, &env).await?.allows(Permission::ResourceRead) {
            out.push(dto(&state, &s));
        }
    }
    Ok(Json(out))
}

async fn load(state: &AppState, auth: &Auth, id: i64, p: Permission) -> ApiResult<(StackRecord, Environment)> {
    let s = state.store().stack(id).await?;
    let env = state.store().environment(s.environment_id).await?;
    require(state, auth, &env, p).await?;
    Ok((s, env))
}

/// `GET /api/stacks/{id}`.
pub async fn get(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<Json<Stack>> {
    let (s, _) = load(&state, &auth, id, Permission::ResourceRead).await?;
    Ok(Json(dto(&state, &s)))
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
    let result = async {
        let vars = match &p.env {
            Some(e) => env_vars(e)?,
            None => s.env.clone(),
        };
        let content = match &p.stackfilecontent {
            Some(c) if !c.trim().is_empty() => c.clone(),
            _ => tokio::fs::read_to_string(dir(&state, id).join(&s.entry_point)).await.map_err(ApiError::internal)?,
        };
        write_files(&state, id, &content, &vars).await?;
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
    spawn_operation(state, rec, env, Action::Up { pull: p.pullimage || p.repullimageandredeploy }, status::ACTIVE);
    Ok(Json(out))
}

async fn start_stop(state: AppState, auth: Auth, id: i64, start: bool) -> ApiResult<Json<Stack>> {
    let (s, env) = load(&state, &auth, id, Permission::StackDeploy).await?;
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
    if !state.try_lock_stack(id) {
        return Err(busy());
    }
    let r = run(&state, &s, &env, Action::Down).await;
    state.unlock_stack(id);
    if let Err(e) = r {
        return Err(ApiError::new(StatusCode::BAD_GATEWAY, "Unable to remove the stack", tail(&e)));
    }
    let _ = tokio::fs::remove_dir_all(dir(&state, id)).await;
    state.store().delete_stack(id).await?;
    Ok(StatusCode::NO_CONTENT)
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
