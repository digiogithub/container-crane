//! `POST /api/stacks/{id}/migrate`: moves a stack to another environment (and/or name).
//! The stack is deployed on the target first and only then removed from the source,
//! so a failed deploy leaves it where it was.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use crane_compat::stacks::Stack;
use crane_core::rbac::Permission;
use serde::Deserialize;

use super::super::auth::Auth;
use super::super::error::{ApiError, ApiResult, parse_body};
use super::{
    Action, KUBERNETES, busy, check_compose_stack, check_swarm, dir, docker_env, dto, kube_apply, kube_delete, load,
    project_name, require, run, status, stored_manifest, tail,
};
use crate::state::AppState;

#[derive(Debug, Deserialize)]
struct MigratePayload {
    #[serde(default)]
    endpointid: Option<i64>,
    #[serde(default)]
    swarmid: Option<String>,
    #[serde(default)]
    name: Option<String>,
}

/// `POST /api/stacks/{id}/migrate?endpointId=` `{EndpointID, SwarmID, Name}` (needs
/// `delete` on the source environment and `stack.deploy` on the target).
pub async fn migrate(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<Json<Stack>> {
    let p: MigratePayload = parse_body(&body)?;
    let (s, src) = load(&state, &auth, id, Permission::Delete).await?;
    let target_id = p.endpointid.ok_or_else(|| ApiError::bad_request("EndpointID is required"))?;
    let name = p.name.map(|n| n.trim().to_lowercase()).filter(|n| !n.is_empty()).unwrap_or_else(|| s.name.clone());
    project_name(&name)
        .map_err(|_| ApiError::bad_request("Invalid stack name (lowercase letters, digits, - and _)"))?;
    if target_id == s.environment_id && name == s.name {
        return Err(ApiError::bad_request("The stack is already there: pick another environment or name"));
    }
    if s.git.is_none() && tokio::fs::metadata(dir(&state, s.id).join(&s.entry_point)).await.is_err() {
        return Err(ApiError::bad_request("The stack's files are missing"));
    }
    let target = if s.stack_type == KUBERNETES {
        let env = state.store().environment(target_id).await?;
        if !env.kind.is_kubernetes() {
            return Err(ApiError::bad_request("A Kubernetes stack needs a Kubernetes environment"));
        }
        env
    } else {
        docker_env(&state, target_id).await?
    };
    require(&state, &auth, &target, Permission::StackDeploy).await?;
    let swarm = if s.stack_type == KUBERNETES {
        None
    } else {
        let content = tokio::fs::read_to_string(dir(&state, s.id).join(&s.entry_point)).await.ok();
        check_compose_stack(&state, &auth, &target, content.as_deref()).await?;
        check_swarm(&state, &target, s.stack_type, p.swarmid.as_deref()).await?
    };
    if state.store().stacks().await?.iter().any(|o| o.environment_id == target.id && o.name == name && o.id != s.id) {
        return Err(ApiError::conflict("A stack with this name already exists on the environment"));
    }
    if !state.try_lock_stack(id) {
        return Err(busy());
    }
    let mut moved = s.clone();
    moved.environment_id = target.id;
    moved.name = name.clone();
    moved.swarm_id = swarm.clone();
    let result = async {
        if s.stack_type == KUBERNETES {
            let yaml = stored_manifest(&state, &s).await?;
            kube_apply(&state, &auth, &moved, &target, "", &yaml, false).await?;
            if let Err(e) = kube_delete(&state, &auth, &s, &src).await {
                let _ = kube_delete(&state, &auth, &moved, &target).await;
                return Err(e);
            }
        } else {
            run(&state, &moved, &target, Action::Up { pull: false }).await.map_err(|e| {
                ApiError::new(axum::http::StatusCode::BAD_GATEWAY, "Unable to deploy on the target", tail(&e))
            })?;
            if let Err(e) = run(&state, &s, &src, Action::Down).await {
                let _ = run(&state, &moved, &target, Action::Down).await;
                return Err(ApiError::new(
                    axum::http::StatusCode::BAD_GATEWAY,
                    "Unable to remove the stack from the source",
                    tail(&e),
                ));
            }
        }
        state.store().move_stack(id, target.id, &name, swarm.as_deref()).await?;
        state.store().set_stack_status(id, status::ACTIVE, "").await?;
        // Ownership follows the stack.
        let kind = crane_core::ownership::kind::STACK;
        let old_rid = super::super::ownership::stack_resource_id(s.environment_id, &s.name);
        if let Some(mut rc) = state.store().resource_control_for(kind, &old_rid).await? {
            let old = rc.id;
            rc.resource_id = super::super::ownership::stack_resource_id(target.id, &name);
            state.store().create_resource_control(&rc).await?;
            state.store().delete_resource_control(old).await?;
        }
        Ok::<_, ApiError>(())
    }
    .await;
    state.unlock_stack(id);
    result?;
    Ok(Json(dto(&state, &state.store().stack(id).await?)))
}
