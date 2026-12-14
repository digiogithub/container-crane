//! Users: first administrator, current user, API keys.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use crane_compat::users::{
    ApiKey, ApiKeyCreatePayload, ApiKeyCreated, User as UserDto, UserCreatePayload, UserPasswordPayload,
    UserUpdatePayload,
};
use crane_core::model::{GlobalRole, User};
use crane_store::{ApiKeyRecord, NewUser};
use subtle_eq::ct_eq;

use super::auth::{Auth, AuthMethod};
use super::error::{ApiError, ApiResult, parse_body};
use crate::state::AppState;

fn dto(u: &User) -> UserDto {
    UserDto { id: u.id, username: u.username.clone(), role: u.role.compat_code() }
}

fn key_dto(k: &ApiKeyRecord) -> ApiKey {
    ApiKey {
        id: k.id,
        user_id: k.user_id,
        description: k.description.clone(),
        prefix: k.prefix.clone(),
        date_created: k.created_at,
        last_used: k.last_used.unwrap_or(0),
        digest: k.digest.clone(),
    }
}

/// `GET /api/users/admin/check`: 204 when an administrator exists, 404 otherwise.
pub async fn admin_check(State(state): State<AppState>) -> ApiResult<StatusCode> {
    if state.store().count_admins().await? > 0 {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found("No administrator account found"))
    }
}

/// `POST /api/users/admin/init`: creates the first administrator (setup token, window).
pub async fn admin_init(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> ApiResult<Json<UserDto>> {
    first_start_allowed(&state, &headers).await?;
    let p: UserCreatePayload = parse_body(&body)?;
    if p.username.trim().is_empty() {
        return Err(ApiError::bad_request("Username is required"));
    }
    crane_auth::password::check_policy(&p.password, state.config().password_min_length)
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    let hash = crane_auth::password::hash(&p.password).map_err(ApiError::internal)?;
    let u = state
        .store()
        .create_user(NewUser {
            id: None,
            username: p.username.trim().into(),
            password_hash: Some(hash),
            role: GlobalRole::Admin,
        })
        .await?;
    Ok(Json(dto(&u)))
}

/// `GET /api/users/me`.
pub async fn me(auth: Auth) -> Json<UserDto> {
    Json(dto(&auth.user))
}

fn require_self_or_admin(auth: &Auth, id: i64) -> ApiResult<()> {
    if auth.user.id == id || auth.principal.is_admin() { Ok(()) } else { Err(ApiError::forbidden("Not your account")) }
}

/// `GET /api/users/{id}/tokens`.
pub async fn list_tokens(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> ApiResult<Json<Vec<ApiKey>>> {
    require_self_or_admin(&auth, id)?;
    Ok(Json(state.store().api_keys_of(id).await?.iter().map(key_dto).collect()))
}

/// `POST /api/users/{id}/tokens`: only for oneself, only with a session (not an API key),
/// and the password is re-checked for users that have one.
pub async fn create_token(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<impl IntoResponse> {
    if auth.user.id != id {
        return Err(ApiError::forbidden("API keys can only be created for your own account"));
    }
    if auth.method == AuthMethod::ApiKey {
        return Err(ApiError::forbidden("API keys cannot create API keys"));
    }
    let p: ApiKeyCreatePayload = parse_body(&body)?;
    let rec = state.store().user(id).await?;
    if let Some(hash) = rec.password_hash.as_deref()
        && crane_auth::password::verify(&p.password, hash).is_none()
    {
        return Err(ApiError::forbidden("Invalid password"));
    }
    let k = crane_auth::apikey::generate();
    let stored = state.store().create_api_key(id, &p.description, &k.prefix, &k.digest).await?;
    Ok((StatusCode::OK, Json(ApiKeyCreated { raw_api_key: k.raw, api_key: key_dto(&stored) })))
}

/// `DELETE /api/users/{id}/tokens/{key_id}`.
pub async fn delete_token(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, key_id)): Path<(i64, i64)>,
) -> ApiResult<StatusCode> {
    require_self_or_admin(&auth, id)?;
    state.store().delete_api_key(id, key_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Checks shared by first-start operations (admin init, restore): no administrator
/// yet, setup window open, setup token when one was issued.
pub(super) async fn first_start_allowed(state: &AppState, headers: &HeaderMap) -> ApiResult<()> {
    if state.store().count_admins().await? > 0 {
        return Err(ApiError::conflict("An administrator user already exists"));
    }
    if !state.setup_window_open() {
        return Err(ApiError::forbidden(
            "The setup window has closed for security reasons; restart the server to open it again",
        ));
    }
    if let Some(expected) = state.setup_token() {
        let given = headers.get("x-setup-token").and_then(|v| v.to_str().ok()).unwrap_or("");
        if !ct_eq(given, expected) {
            return Err(ApiError::forbidden("Missing or invalid setup token (see the server log)"));
        }
    }
    Ok(())
}

mod subtle_eq {
    /// Constant-time string comparison (length leaks, content does not).
    pub fn ct_eq(a: &str, b: &str) -> bool {
        a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
    }
}

/// `GET /api/users`: administrators see every user, others only themselves.
pub async fn list(State(state): State<AppState>, auth: Auth) -> ApiResult<Json<Vec<UserDto>>> {
    if auth.principal.is_admin() {
        Ok(Json(state.store().users().await?.iter().map(dto).collect()))
    } else {
        Ok(Json(vec![dto(&auth.user)]))
    }
}

/// `DELETE /api/users/{id}` (admin; the last administrator cannot be removed).
pub async fn delete(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    auth.require_admin()?;
    let target = state.store().user(id).await?;
    if target.user.role == GlobalRole::Admin && state.store().count_admins().await? <= 1 {
        return Err(ApiError::conflict("Cannot remove the last administrator"));
    }
    state.store().delete_user(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/users/{id}` (oneself, or an administrator).
pub async fn get(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<Json<UserDto>> {
    require_self_or_admin(&auth, id)?;
    Ok(Json(dto(&state.store().user(id).await?.user)))
}

/// Checks the current password (users without one, SSO-only, cannot set one here).
async fn change_password(state: &AppState, id: i64, current: Option<&str>, new: &str) -> ApiResult<()> {
    let rec = state.store().user(id).await?;
    if let Some(current) = current {
        let ok = rec.password_hash.as_deref().is_some_and(|h| crane_auth::password::verify(current, h).is_some());
        if !ok {
            return Err(ApiError::forbidden("Current password doesn't match"));
        }
    }
    crane_auth::password::check_policy(new, state.config().password_min_length)
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    let hash = crane_auth::password::hash(new).map_err(ApiError::internal)?;
    state.store().set_password_hash(id, &hash).await?;
    Ok(())
}

/// `PUT /api/users/{id}`: administrators may rename, change the role and reset the
/// password; users may change their own password (with the current one).
pub async fn update(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<Json<UserDto>> {
    require_self_or_admin(&auth, id)?;
    let p: UserUpdatePayload = parse_body(&body)?;
    let admin = auth.principal.is_admin();
    let target = state.store().user(id).await?;
    let username = p.username.as_deref().map(str::trim).filter(|u| *u != target.user.username);
    let role = match p.role {
        Some(code) => Some(GlobalRole::from_compat_code(code).ok_or_else(|| ApiError::bad_request("Invalid role"))?),
        None => None,
    }
    .filter(|r| *r != target.user.role);
    if (username.is_some() || role.is_some()) && !admin {
        return Err(ApiError::forbidden("Only administrators can change the username or role"));
    }
    if username.is_some_and(str::is_empty) {
        return Err(ApiError::bad_request("Username is required"));
    }
    if role == Some(GlobalRole::User)
        && target.user.role == GlobalRole::Admin
        && state.store().count_admins().await? <= 1
    {
        return Err(ApiError::conflict("Cannot demote the last administrator"));
    }
    if let Some(new) = p.newpassword.as_deref().filter(|s| !s.is_empty()) {
        // Administrators reset other users' passwords without the current one.
        let current = if admin && auth.user.id != id { None } else { Some(p.password.as_deref().unwrap_or("")) };
        change_password(&state, id, current, new).await?;
    }
    state.store().update_user(id, username, role).await?;
    Ok(Json(dto(&state.store().user(id).await?.user)))
}

/// `PUT /api/users/{id}/passwd`: change one's own password (204).
pub async fn passwd(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<StatusCode> {
    if auth.user.id != id {
        return Err(ApiError::forbidden("You can only change your own password"));
    }
    if auth.method == AuthMethod::ApiKey {
        return Err(ApiError::forbidden("Use a session, not an API key, to change your password"));
    }
    let p: UserPasswordPayload = parse_body(&body)?;
    change_password(&state, id, Some(&p.password), &p.newpassword).await?;
    Ok(StatusCode::NO_CONTENT)
}
