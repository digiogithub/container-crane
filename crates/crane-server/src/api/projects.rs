//! Projects (ADR 0018): named views over namespaces of a Kubernetes environment, listed
//! to the users who can reach those namespaces. Administrators manage them.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use crane_store::{Project, ProjectLink};

use super::auth::Auth;
use super::environments::{access, valid_namespace};
use super::error::{ApiError, ApiResult};
use crate::state::AppState;

const MAX_NAMESPACES: usize = 50;
const MAX_LINKS: usize = 20;

/// The project as `auth` may see it: `None` when none of its namespaces is reachable.
/// Namespace-restricted users get only the namespaces granted to them.
async fn view(state: &AppState, auth: &Auth, mut p: Project) -> ApiResult<Option<Project>> {
    if auth.principal.is_admin() {
        return Ok(Some(p));
    }
    let Ok(env) = state.store().environment(p.environment_id).await else { return Ok(None) };
    let acc = access(state, auth, &env).await?;
    if !acc.has_any() {
        return Ok(None);
    }
    if acc.admin || !acc.namespace_restricted {
        return Ok(Some(p));
    }
    let allowed = state.store().namespaces_for(env.id, auth.user.id, &auth.principal.teams).await?;
    p.namespaces.retain(|ns| allowed.contains(ns));
    Ok((!p.namespaces.is_empty()).then_some(p))
}

/// `GET /api/crane/projects`: the projects the caller can open.
pub async fn list(State(state): State<AppState>, auth: Auth) -> ApiResult<Json<Vec<Project>>> {
    let mut out = Vec::new();
    for p in state.store().projects().await? {
        if let Some(p) = view(&state, &auth, p).await? {
            out.push(p);
        }
    }
    Ok(Json(out))
}

/// `GET /api/crane/projects/{id}`.
pub async fn get(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<Json<Project>> {
    let p = state.store().project(id).await?;
    view(&state, &auth, p).await?.map(Json).ok_or_else(|| ApiError::not_found("Project not found"))
}

async fn validate(state: &AppState, mut p: Project) -> ApiResult<Project> {
    p.name = p.name.trim().to_owned();
    p.description = p.description.trim().to_owned();
    if p.name.is_empty() || p.name.chars().count() > 100 {
        return Err(ApiError::bad_request("The name is required (at most 100 characters)"));
    }
    if p.description.chars().count() > 2000 {
        return Err(ApiError::bad_request("The description is too long (at most 2000 characters)"));
    }
    let env =
        state.store().environment(p.environment_id).await.map_err(|_| ApiError::bad_request("Unknown environment"))?;
    if !env.kind.is_kubernetes() {
        return Err(ApiError::bad_request("Projects need a Kubernetes environment"));
    }
    p.namespaces = p.namespaces.iter().map(|n| n.trim().to_owned()).collect();
    p.namespaces.sort();
    p.namespaces.dedup();
    if p.namespaces.is_empty() || p.namespaces.len() > MAX_NAMESPACES {
        return Err(ApiError::bad_request(format!("Give between 1 and {MAX_NAMESPACES} namespaces")));
    }
    if let Some(bad) = p.namespaces.iter().find(|n| !valid_namespace(n)) {
        return Err(ApiError::bad_request(format!("Invalid namespace name: {bad}")));
    }
    if p.links.len() > MAX_LINKS {
        return Err(ApiError::bad_request(format!("At most {MAX_LINKS} links")));
    }
    p.links = p
        .links
        .into_iter()
        .map(|l| ProjectLink { label: l.label.trim().to_owned(), url: l.url.trim().to_owned() })
        .collect();
    for l in &p.links {
        let lower = l.url.to_ascii_lowercase();
        if l.label.is_empty() || l.label.chars().count() > 100 {
            return Err(ApiError::bad_request("Each link needs a label (at most 100 characters)"));
        }
        if !(lower.starts_with("https://") || lower.starts_with("http://")) || l.url.len() > 2000 {
            return Err(ApiError::bad_request(format!("Links must be http(s) URLs: {}", l.url)));
        }
    }
    Ok(p)
}

/// `POST /api/crane/projects` (admin).
pub async fn create(
    State(state): State<AppState>,
    auth: Auth,
    Json(body): Json<Project>,
) -> ApiResult<(StatusCode, Json<Project>)> {
    auth.require_admin()?;
    let p = validate(&state, body).await?;
    Ok((StatusCode::CREATED, Json(state.store().create_project(&p).await?)))
}

/// `PUT /api/crane/projects/{id}` (admin): replaces the project.
pub async fn update(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    Json(body): Json<Project>,
) -> ApiResult<Json<Project>> {
    auth.require_admin()?;
    state.store().project(id).await?;
    let p = validate(&state, Project { id, ..body }).await?;
    Ok(Json(state.store().update_project(&p).await?))
}

/// `DELETE /api/crane/projects/{id}` (admin).
pub async fn delete(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    auth.require_admin()?;
    state.store().delete_project(id).await?;
    Ok(StatusCode::NO_CONTENT)
}
