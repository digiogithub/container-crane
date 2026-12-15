//! Projects (ADR 0018, 0019): named views over namespaces (or picked workloads) of a
//! Kubernetes environment, listed to the users who can reach those namespaces.
//! Administrators manage them; leaders of teams with access manage their alert channels.

use std::collections::BTreeSet;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use crane_core::rbac::{Principal, Subject, Target, effective_access};
use crane_store::{Project, ProjectLink};

use super::auth::Auth;
use super::environments::{access, valid_namespace};
use super::error::{ApiError, ApiResult};
use crate::state::AppState;

const MAX_NAMESPACES: usize = 50;
const MAX_LINKS: usize = 20;
const MAX_RESOURCES: usize = 500;
/// Workload kinds a project can pick.
pub(crate) const KINDS: [&str; 4] = ["deployment", "statefulset", "daemonset", "cronjob"];

/// A Kubernetes object name (DNS-1123 subdomain).
fn valid_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 253
        && n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '.')
        && n.starts_with(|c: char| c.is_ascii_alphanumeric())
        && n.ends_with(|c: char| c.is_ascii_alphanumeric())
}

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
    p.resources.retain(|r| allowed.contains(&r.namespace));
    Ok((!p.namespaces.is_empty()).then_some(p))
}

/// Namespaces of `p` whose alerts a channel set up by `principal` may carry: every one
/// for administrators; otherwise those that a team `principal` leads can reach (a team
/// with full access to the environment reaches them all). Empty: the caller may not
/// manage the project's channels.
pub(crate) async fn channel_reach(state: &AppState, principal: &Principal, p: &Project) -> ApiResult<BTreeSet<String>> {
    let all: BTreeSet<String> = p.namespaces.iter().cloned().collect();
    if principal.is_admin() {
        return Ok(all);
    }
    let Ok(env) = state.store().environment(p.environment_id).await else { return Ok(BTreeSet::new()) };
    let led: Vec<i64> = state
        .store()
        .memberships()
        .await?
        .into_iter()
        .filter(|m| m.user_id == principal.user_id && m.leader)
        .map(|m| m.team_id)
        .collect();
    if led.is_empty() {
        return Ok(BTreeSet::new());
    }
    let bindings: Vec<_> = state.store().role_bindings().await?.into_iter().map(|(_, b)| b).collect();
    let target = Target { environment: env.id, group: env.group_id };
    let mut reach = BTreeSet::new();
    for team in led {
        // Only what the team grants: a leader's personal access does not count.
        let team_bindings: Vec<_> = bindings.iter().filter(|b| b.subject == Subject::Team(team)).cloned().collect();
        let as_team = Principal { user_id: principal.user_id, role: principal.role, teams: vec![team] };
        let acc = effective_access(&as_team, target, &team_bindings);
        if !acc.has_any() {
            continue;
        }
        if acc.admin || !acc.namespace_restricted {
            return Ok(all);
        }
        // User ids start at 1: 0 matches no personal grant.
        let granted = state.store().namespaces_for(env.id, 0, &[team]).await?;
        reach.extend(all.iter().filter(|ns| granted.contains(*ns)).cloned());
    }
    Ok(reach)
}

/// [`channel_reach`] of the user who created a channel, as of now (`None`: unknown).
pub(crate) async fn channel_reach_of(
    state: &AppState,
    user: Option<i64>,
    p: &Project,
) -> anyhow::Result<BTreeSet<String>> {
    let Some(id) = user else { return Ok(BTreeSet::new()) };
    let Ok(rec) = state.store().user(id).await else { return Ok(BTreeSet::new()) };
    let teams = state.store().teams_of(id).await?;
    let principal = Principal { user_id: id, role: rec.user.role, teams };
    channel_reach(state, &principal, p).await.map_err(|e| anyhow::anyhow!("{e:?}"))
}

/// A project whose channels the caller may manage, and the namespaces they reach.
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedProject {
    id: i64,
    name: String,
    environment_id: i64,
    namespaces: Vec<String>,
}

/// `GET /api/crane/projects/managed`: projects whose alert channels the caller manages.
pub async fn managed(State(state): State<AppState>, auth: Auth) -> ApiResult<Json<Vec<ManagedProject>>> {
    let mut out = Vec::new();
    for p in state.store().projects().await? {
        let reach = channel_reach(&state, &auth.principal, &p).await?;
        if !reach.is_empty() {
            out.push(ManagedProject {
                id: p.id,
                name: p.name,
                environment_id: p.environment_id,
                namespaces: reach.into_iter().collect(),
            });
        }
    }
    Ok(Json(out))
}

/// The project `id` if the caller may manage its channels: 404 when they cannot see it,
/// 403 when they see it but lead no team with access.
pub(crate) async fn managed_project(state: &AppState, auth: &Auth, id: i64) -> ApiResult<Project> {
    let p = state.store().project(id).await?;
    if !channel_reach(state, &auth.principal, &p).await?.is_empty() {
        return Ok(p);
    }
    if view(state, auth, p).await?.is_some() {
        return Err(ApiError::forbidden(
            "Team leader of a team with access to this project, or administrator, required",
        ));
    }
    Err(ApiError::not_found("Project not found"))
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
    p.resources.sort();
    p.resources.dedup();
    if p.resources.len() > MAX_RESOURCES {
        return Err(ApiError::bad_request(format!("At most {MAX_RESOURCES} resources")));
    }
    for r in &p.resources {
        if !p.namespaces.contains(&r.namespace) {
            return Err(ApiError::bad_request(format!(
                "Resource {}/{} is outside the project's namespaces",
                r.namespace, r.name
            )));
        }
        if !KINDS.contains(&r.kind.as_str()) {
            return Err(ApiError::bad_request(format!("Unsupported resource kind: {}", r.kind)));
        }
        if !valid_name(&r.name) {
            return Err(ApiError::bad_request(format!("Invalid resource name: {}", r.name)));
        }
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
