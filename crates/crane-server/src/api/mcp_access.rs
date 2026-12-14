//! Who may use the MCP management tools (ADR 0014, amended 2026-12-14): nobody by
//! default; administrators grant them to users, teams or account roles. The global
//! `McpWriteTools` setting is an upper bound, and RBAC still applies to every call.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use crane_core::model::GlobalRole;
use crane_core::rbac::Principal;
use crane_store::{McpGrant, McpGrantKind};
use serde::{Deserialize, Serialize};

use super::auth::Auth;
use super::error::{ApiError, ApiResult, parse_body};
use crate::state::AppState;

/// Account role ids in grants (the compatible `Role` values).
const ROLE_ADMIN: i64 = 1;
const ROLE_STANDARD: i64 = 2;

fn role_id(role: GlobalRole) -> i64 {
    if role == GlobalRole::Admin { ROLE_ADMIN } else { ROLE_STANDARD }
}

#[derive(Debug, Serialize)]
pub struct Grants {
    /// Global upper bound (`McpWriteTools`).
    pub global: bool,
    pub roles: Vec<i64>,
    pub teams: Vec<i64>,
    pub users: Vec<i64>,
}

/// Why a user may (or may not) use management tools.
#[derive(Debug, Serialize)]
pub struct WriteAccess {
    pub user_id: i64,
    pub allowed: bool,
    pub global: bool,
    /// Grants that apply: `user`, `role:1`, `team:3`...
    pub sources: Vec<String>,
}

async fn global(state: &AppState) -> bool {
    state.runtime_settings().await.mcp_write_tools.unwrap_or(true)
}

fn sources(grants: &[McpGrant], p: &Principal) -> Vec<String> {
    let mut out = Vec::new();
    for g in grants {
        match g.kind {
            McpGrantKind::User if g.subject_id == p.user_id => out.push("user".to_owned()),
            McpGrantKind::Role if g.subject_id == role_id(p.role) => out.push(format!("role:{}", g.subject_id)),
            McpGrantKind::Team if p.teams.contains(&g.subject_id) => out.push(format!("team:{}", g.subject_id)),
            _ => {}
        }
    }
    out
}

/// Effective access of `p`.
pub async fn write_access(state: &AppState, p: &Principal) -> ApiResult<WriteAccess> {
    let grants = state.store().mcp_write_grants().await?;
    let sources = sources(&grants, p);
    let global = global(state).await;
    Ok(WriteAccess { user_id: p.user_id, allowed: global && !sources.is_empty(), global, sources })
}

/// `GET /api/crane/mcp/write-grants` (admin).
pub async fn list(State(state): State<AppState>, auth: Auth) -> ApiResult<Json<Grants>> {
    auth.require_admin()?;
    let grants = state.store().mcp_write_grants().await?;
    let pick = |k: McpGrantKind| grants.iter().filter(|g| g.kind == k).map(|g| g.subject_id).collect();
    Ok(Json(Grants {
        global: global(&state).await,
        roles: pick(McpGrantKind::Role),
        teams: pick(McpGrantKind::Team),
        users: pick(McpGrantKind::User),
    }))
}

#[derive(Debug, Deserialize)]
struct GrantBody {
    enabled: bool,
}

/// `PUT /api/crane/mcp/write-grants/{kind}/{id}` (admin) `{"enabled": bool}`; kind is
/// `user`, `team` or `role` (1 administrator, 2 standard user).
pub async fn set(
    State(state): State<AppState>,
    auth: Auth,
    Path((kind, id)): Path<(String, i64)>,
    body: Bytes,
) -> ApiResult<StatusCode> {
    auth.require_admin()?;
    let kind = McpGrantKind::parse(&kind).ok_or_else(|| ApiError::bad_request("kind must be user, team or role"))?;
    let b: GrantBody = parse_body(&body)?;
    match kind {
        McpGrantKind::User => {
            state.store().user(id).await?;
        }
        McpGrantKind::Team => {
            state.store().team(id).await?;
        }
        McpGrantKind::Role if id == ROLE_ADMIN || id == ROLE_STANDARD => {}
        McpGrantKind::Role => return Err(ApiError::bad_request("role must be 1 (administrator) or 2 (standard user)")),
    }
    state.store().set_mcp_write_grant(kind, id, b.enabled).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
pub struct AccessQuery {
    #[serde(default, alias = "userId")]
    user_id: Option<i64>,
}

/// `GET /api/crane/mcp/write-access[?user_id=]`: the caller's effective access, or
/// (administrators) another user's.
pub async fn access(
    State(state): State<AppState>,
    auth: Auth,
    Query(q): Query<AccessQuery>,
) -> ApiResult<Json<WriteAccess>> {
    let principal = match q.user_id {
        Some(id) if id != auth.principal.user_id => {
            auth.require_admin()?;
            let user = state.store().user(id).await?;
            let teams =
                state.store().memberships().await?.into_iter().filter(|m| m.user_id == id).map(|m| m.team_id).collect();
            Principal { user_id: id, role: user.user.role, teams }
        }
        _ => auth.principal.clone(),
    };
    Ok(Json(write_access(&state, &principal).await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grants_match_user_role_and_teams() {
        let g = |kind, subject_id| McpGrant { kind, subject_id };
        let grants = [g(McpGrantKind::Team, 7), g(McpGrantKind::Role, 1), g(McpGrantKind::User, 42)];
        let user = Principal { user_id: 5, role: GlobalRole::User, teams: vec![3] };
        assert!(sources(&grants, &user).is_empty());
        let member = Principal { teams: vec![3, 7], ..user.clone() };
        assert_eq!(sources(&grants, &member), ["team:7"]);
        let admin = Principal { user_id: 42, role: GlobalRole::Admin, teams: vec![] };
        assert_eq!(sources(&grants, &admin), ["role:1", "user"]);
    }
}
