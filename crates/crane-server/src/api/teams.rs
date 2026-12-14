//! Compatible teams and team memberships. Administrators manage everything; team
//! leaders manage the memberships of the teams they lead.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use crane_compat::teams::{
    MembershipPayload, Team, TeamCreatePayload, TeamMembership, TeamUpdatePayload, membership_role,
};
use crane_store::{Membership, StoreError, TeamRecord};

use super::auth::Auth;
use super::error::{ApiError, ApiResult, parse_body};
use crate::state::AppState;

fn team(t: TeamRecord) -> Team {
    Team { id: t.id, name: t.name }
}

fn membership(m: Membership) -> TeamMembership {
    TeamMembership {
        id: m.id,
        user_id: m.user_id,
        team_id: m.team_id,
        role: if m.leader { membership_role::LEADER } else { membership_role::MEMBER },
    }
}

fn leader_flag(role: i64) -> ApiResult<bool> {
    match role {
        membership_role::LEADER => Ok(true),
        membership_role::MEMBER => Ok(false),
        _ => Err(ApiError::bad_request("Invalid membership role")),
    }
}

fn valid_name(name: &str) -> ApiResult<&str> {
    let n = name.trim();
    if n.is_empty() || n.len() > 128 {
        return Err(ApiError::bad_request("Invalid team name"));
    }
    Ok(n)
}

/// Admins, or the leader of `team_id`.
async fn require_manager(state: &AppState, auth: &Auth, team_id: i64) -> ApiResult<()> {
    if auth.principal.is_admin() {
        return Ok(());
    }
    match state.store().membership_of(team_id, auth.user.id).await {
        Ok(m) if m.leader => Ok(()),
        Ok(_) | Err(StoreError::NotFound) => Err(ApiError::forbidden("Team leader or administrator access required")),
        Err(e) => Err(e.into()),
    }
}

/// `GET /api/teams`: all teams for administrators, own teams otherwise.
pub async fn list(State(state): State<AppState>, auth: Auth) -> ApiResult<Json<Vec<Team>>> {
    let all = state.store().teams().await?;
    let out = if auth.principal.is_admin() {
        all
    } else {
        all.into_iter().filter(|t| auth.principal.teams.contains(&t.id)).collect()
    };
    Ok(Json(out.into_iter().map(team).collect()))
}

/// `POST /api/teams` (admin).
pub async fn create(State(state): State<AppState>, auth: Auth, body: Bytes) -> ApiResult<Json<Team>> {
    auth.require_admin()?;
    let p: TeamCreatePayload = parse_body(&body)?;
    let id = state.store().create_team(valid_name(&p.name)?).await?;
    for leader in p.teamleaders {
        state.store().user(leader).await?;
        state.store().add_team_member(id, leader, true).await?;
    }
    Ok(Json(team(state.store().team(id).await?)))
}

/// `GET /api/teams/{id}`.
pub async fn get(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<Json<Team>> {
    if !auth.principal.is_admin() && !auth.principal.teams.contains(&id) {
        return Err(ApiError::forbidden("Not a member of this team"));
    }
    Ok(Json(team(state.store().team(id).await?)))
}

/// `PUT /api/teams/{id}` (admin).
pub async fn update(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<Json<Team>> {
    auth.require_admin()?;
    let p: TeamUpdatePayload = parse_body(&body)?;
    if let Some(name) = p.name {
        state.store().rename_team(id, valid_name(&name)?).await?;
    }
    Ok(Json(team(state.store().team(id).await?)))
}

/// `DELETE /api/teams/{id}` (admin).
pub async fn delete(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    auth.require_admin()?;
    state.store().delete_team(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/teams/{id}/memberships` (admin or team leader).
pub async fn team_memberships(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> ApiResult<Json<Vec<TeamMembership>>> {
    require_manager(&state, &auth, id).await?;
    let all = state.store().memberships().await?;
    Ok(Json(all.into_iter().filter(|m| m.team_id == id).map(membership).collect()))
}

/// `GET /api/users/{id}/memberships` (admin or the user).
pub async fn user_memberships(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> ApiResult<Json<Vec<TeamMembership>>> {
    if !auth.principal.is_admin() && auth.user.id != id {
        return Err(ApiError::forbidden("Access denied"));
    }
    let all = state.store().memberships().await?;
    Ok(Json(all.into_iter().filter(|m| m.user_id == id).map(membership).collect()))
}

/// `GET /api/team_memberships` (admin).
pub async fn list_memberships(State(state): State<AppState>, auth: Auth) -> ApiResult<Json<Vec<TeamMembership>>> {
    auth.require_admin()?;
    Ok(Json(state.store().memberships().await?.into_iter().map(membership).collect()))
}

/// `POST /api/team_memberships` (admin or leader of the team). Leaders cannot appoint
/// other leaders.
pub async fn create_membership(
    State(state): State<AppState>,
    auth: Auth,
    body: Bytes,
) -> ApiResult<Json<TeamMembership>> {
    let p: MembershipPayload = parse_body(&body)?;
    let leader = leader_flag(p.role)?;
    require_manager(&state, &auth, p.teamid).await?;
    if leader && !auth.principal.is_admin() {
        return Err(ApiError::forbidden("Only administrators can appoint team leaders"));
    }
    state.store().team(p.teamid).await?;
    state.store().user(p.userid).await?;
    if state.store().membership_of(p.teamid, p.userid).await.is_ok() {
        return Err(ApiError::conflict("Team membership already exists"));
    }
    state.store().add_team_member(p.teamid, p.userid, leader).await?;
    Ok(Json(membership(state.store().membership_of(p.teamid, p.userid).await?)))
}

/// `PUT /api/team_memberships/{id}` (admin): changes the role.
pub async fn update_membership(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<Json<TeamMembership>> {
    auth.require_admin()?;
    let p: MembershipPayload = parse_body(&body)?;
    let current = state.store().membership(id).await?;
    if current.team_id != p.teamid || current.user_id != p.userid {
        return Err(ApiError::bad_request("A membership cannot move to another team or user"));
    }
    state.store().set_membership_leader(id, leader_flag(p.role)?).await?;
    Ok(Json(membership(state.store().membership(id).await?)))
}

/// `DELETE /api/team_memberships/{id}` (admin or leader of the team).
pub async fn delete_membership(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    let m = state.store().membership(id).await?;
    require_manager(&state, &auth, m.team_id).await?;
    if m.leader && !auth.principal.is_admin() {
        return Err(ApiError::forbidden("Only administrators can remove team leaders"));
    }
    state.store().delete_membership(id).await?;
    Ok(StatusCode::NO_CONTENT)
}
