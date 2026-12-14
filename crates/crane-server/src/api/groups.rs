//! Compatible environment groups, tags and `PUT /api/endpoints/{id}` (admin only).

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use crane_compat::endpoints::Endpoint;
use crane_compat::groups::{
    EndpointGroup, EndpointUpdatePayload, GroupCreatePayload, GroupUpdatePayload, Tag, TagCreatePayload,
};
use crane_core::model::EnvironmentKind;
use crane_store::{EnvironmentUpdate, GroupRecord, StoreError, TagRecord};

use super::auth::Auth;
use super::error::{ApiError, ApiResult, parse_body};
use crate::state::AppState;

fn tag(t: TagRecord) -> Tag {
    Tag {
        id: t.id,
        name: t.name,
        endpoints: t.environment_ids.iter().map(|i| (i.to_string(), true)).collect(),
        endpoint_groups: t.group_ids.iter().map(|i| (i.to_string(), true)).collect(),
    }
}

fn group(g: GroupRecord) -> EndpointGroup {
    EndpointGroup {
        id: g.id,
        name: g.name,
        description: g.description,
        tag_ids: g.tag_ids,
        user_access_policies: Default::default(),
        team_access_policies: Default::default(),
    }
}

fn with_policies(
    mut g: EndpointGroup,
    policies: &impl Fn(
        crane_core::rbac::Scope,
    ) -> (serde_json::Map<String, serde_json::Value>, serde_json::Map<String, serde_json::Value>),
) -> EndpointGroup {
    let (u, t) = policies(crane_core::rbac::Scope::EnvironmentGroup(g.id));
    g.user_access_policies = u.into_iter().collect();
    g.team_access_policies = t.into_iter().collect();
    g
}

fn name(n: &str) -> ApiResult<&str> {
    let n = n.trim();
    if n.is_empty() || n.len() > 128 { Err(ApiError::bad_request("Invalid name")) } else { Ok(n) }
}

/// `GET /api/tags` (any authenticated user, as in the reference).
pub async fn list_tags(State(state): State<AppState>, _auth: Auth) -> ApiResult<Json<Vec<Tag>>> {
    Ok(Json(state.store().tags().await?.into_iter().map(tag).collect()))
}

/// `POST /api/tags` (admin).
pub async fn create_tag(State(state): State<AppState>, auth: Auth, body: Bytes) -> ApiResult<Json<Tag>> {
    auth.require_admin()?;
    let p: TagCreatePayload = parse_body(&body)?;
    let id = state.store().create_tag(name(&p.name)?).await?;
    let t = state.store().tags().await?.into_iter().find(|t| t.id == id).ok_or(StoreError::NotFound)?;
    Ok(Json(tag(t)))
}

/// `DELETE /api/tags/{id}` (admin).
pub async fn delete_tag(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    auth.require_admin()?;
    state.store().delete_tag(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/endpoint_groups` (admin).
pub async fn list_groups(State(state): State<AppState>, auth: Auth) -> ApiResult<Json<Vec<EndpointGroup>>> {
    auth.require_admin()?;
    let policies = super::environments::access_policies(&state, &auth).await?;
    Ok(Json(state.store().groups().await?.into_iter().map(|g| with_policies(group(g), &policies)).collect()))
}

/// `GET /api/endpoint_groups/{id}` (admin).
pub async fn get_group(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> ApiResult<Json<EndpointGroup>> {
    auth.require_admin()?;
    let policies = super::environments::access_policies(&state, &auth).await?;
    Ok(Json(with_policies(group(state.store().group(id).await?), &policies)))
}

/// `POST /api/endpoint_groups` (admin).
pub async fn create_group(State(state): State<AppState>, auth: Auth, body: Bytes) -> ApiResult<Json<EndpointGroup>> {
    auth.require_admin()?;
    let p: GroupCreatePayload = parse_body(&body)?;
    for e in &p.associatedendpoints {
        state.store().environment(*e).await?;
    }
    let g = state.store().create_group(name(&p.name)?, &p.description, &p.tagids, &p.associatedendpoints).await?;
    Ok(Json(group(g)))
}

/// `PUT /api/endpoint_groups/{id}` (admin).
pub async fn update_group(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<Json<EndpointGroup>> {
    auth.require_admin()?;
    let p: GroupUpdatePayload = parse_body(&body)?;
    let n = match &p.name {
        Some(n) => Some(name(n)?),
        None => None,
    };
    let g = state.store().update_group(id, n, p.description.as_deref(), p.tagids.as_deref()).await?;
    Ok(Json(group(g)))
}

/// `DELETE /api/endpoint_groups/{id}` (admin).
pub async fn delete_group(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    auth.require_admin()?;
    if id == crane_core::model::UNASSIGNED_GROUP_ID {
        return Err(ApiError::bad_request("The Unassigned group cannot be deleted"));
    }
    state.store().delete_group(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /api/endpoint_groups/{id}/endpoints/{endpointId}` (admin): move into the group.
pub async fn add_to_group(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, env)): Path<(i64, i64)>,
) -> ApiResult<StatusCode> {
    auth.require_admin()?;
    state.store().group(id).await?;
    state.store().update_environment(env, EnvironmentUpdate { group_id: Some(id), ..Default::default() }).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /api/endpoint_groups/{id}/endpoints/{endpointId}` (admin): back to Unassigned.
pub async fn remove_from_group(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, env)): Path<(i64, i64)>,
) -> ApiResult<StatusCode> {
    auth.require_admin()?;
    if state.store().environment(env).await?.group_id != id {
        return Err(ApiError::bad_request("The environment is not in this group"));
    }
    state
        .store()
        .update_environment(
            env,
            EnvironmentUpdate { group_id: Some(crane_core::model::UNASSIGNED_GROUP_ID), ..Default::default() },
        )
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /api/endpoints/{id}` (admin).
pub async fn update_endpoint(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<Json<Endpoint>> {
    auth.require_admin()?;
    let p: EndpointUpdatePayload = parse_body(&body)?;
    let current = state.store().environment(id).await?;
    if let Some(url) = &p.url {
        match current.kind {
            EnvironmentKind::Docker => {
                crane_docker::engine::EngineAddr::parse(url).map_err(|e| ApiError::bad_request(e.to_string()))?;
            }
            _ => return Err(ApiError::bad_request("The URL of this environment type cannot be changed")),
        }
    }
    if let Some(g) = p.groupid {
        state.store().group(g).await?;
    }
    let n = match &p.name {
        Some(n) => Some(name(n)?.to_owned()),
        None => None,
    };
    let env = state
        .store()
        .update_environment(
            id,
            EnvironmentUpdate {
                name: n,
                url: p.url,
                public_url: p.publicurl.map(|u| Some(u).filter(|u| !u.is_empty())),
                group_id: p.groupid,
                tag_ids: p.tagids,
            },
        )
        .await?;
    state.forget_engine(id);
    Ok(Json(super::environments::endpoint_dto(&state, env).await?))
}
