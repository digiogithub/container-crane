//! Authentication: the `Auth` extractor and `/api/auth` routes.
//!
//! Credentials are accepted, in order, from `Authorization: Bearer <jwt>`, `X-API-Key`
//! and the session cookie set by the web UI. Cookie-authenticated mutating requests must
//! come from the same origin (`Sec-Fetch-Site` / `Origin`), ADR 0006.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{FromRequestParts, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use crane_compat::users::{AuthenticatePayload, AuthenticateResponse};
use crane_core::model::User;
use crane_core::rbac::Principal;

use super::error::{ApiError, ApiResult, parse_body};
use crate::state::{AppState, now_unix};

/// Name of the session cookie used by the web UI.
pub const SESSION_COOKIE: &str = "crane_session";

/// How the caller authenticated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthMethod {
    Bearer,
    ApiKey,
    Cookie,
    /// Background work acting with a stored user's permissions (stack webhooks, auto-update).
    OnBehalf,
}

/// An authenticated caller.
#[derive(Debug, Clone)]
pub struct Auth {
    pub user: User,
    pub principal: Principal,
    pub method: AuthMethod,
}

impl Auth {
    /// Acts with `username`'s current permissions (for work no request carries a user for).
    pub(crate) async fn on_behalf_of(state: &AppState, username: &str) -> ApiResult<Auth> {
        let rec = state
            .store()
            .user_by_username(username)
            .await
            .map_err(|_| ApiError::forbidden(format!("User {username} no longer exists")))?;
        let teams = state.store().teams_of(rec.user.id).await?;
        let principal = Principal { user_id: rec.user.id, role: rec.user.role, teams };
        Ok(Auth { user: rec.user, principal, method: AuthMethod::OnBehalf })
    }

    pub fn require_admin(&self) -> ApiResult<()> {
        if self.principal.is_admin() { Ok(()) } else { Err(ApiError::forbidden("Administrator access required")) }
    }
}

/// API keys we issue (`ccr_`) or imported (`ptr_`).
pub(crate) fn is_api_key(token: &str) -> bool {
    token.starts_with("ccr_") || token.starts_with("ptr_")
}

/// The credential the caller authenticated with (to hand to tools such as kubectl).
pub(crate) fn raw_credential(headers: &HeaderMap) -> Option<String> {
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer ").or_else(|| v.strip_prefix("bearer ")));
    bearer
        .or_else(|| headers.get("x-api-key").and_then(|v| v.to_str().ok()))
        .or_else(|| cookie_value(headers, SESSION_COOKIE))
        .map(str::to_owned)
}

fn cookie_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(';')).find_map(|kv| {
        let (k, v) = kv.trim().split_once('=')?;
        (k == name).then_some(v)
    })
}

fn same_origin(headers: &HeaderMap) -> bool {
    if let Some(site) = headers.get("sec-fetch-site").and_then(|v| v.to_str().ok()) {
        return matches!(site, "same-origin" | "none");
    }
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok());
    let origin = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok());
    match (host, origin) {
        (Some(h), Some(o)) => o.split_once("://").map(|(_, rest)| rest) == Some(h),
        _ => false,
    }
}

impl FromRequestParts<AppState> for Auth {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let headers = &parts.headers;
        let bearer = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer ").or_else(|| v.strip_prefix("bearer ")));
        let mut api_key = headers.get("x-api-key").and_then(|v| v.to_str().ok());
        // kubectl can only send bearer tokens: accept API keys there too (JWTs never
        // start with these prefixes).
        let bearer = match bearer {
            Some(t) if is_api_key(t) => {
                api_key = api_key.or(Some(t));
                None
            }
            other => other,
        };

        let (user, method) = if let Some(token) = bearer {
            (user_from_jwt(state, token).await?, AuthMethod::Bearer)
        } else if let Some(key) = api_key {
            let rec = state
                .store()
                .use_api_key(&crane_auth::apikey::digest(key))
                .await
                .map_err(|_| ApiError::unauthorized())?;
            (state.store().user(rec.user_id).await.map_err(|_| ApiError::unauthorized())?.user, AuthMethod::ApiKey)
        } else if let Some(token) = cookie_value(headers, SESSION_COOKIE) {
            if !matches!(parts.method, Method::GET | Method::HEAD | Method::OPTIONS) && !same_origin(headers) {
                return Err(ApiError::forbidden("Cross-origin request rejected"));
            }
            (user_from_jwt(state, token).await?, AuthMethod::Cookie)
        } else {
            return Err(ApiError::unauthorized());
        };
        if let Some(slot) = parts.extensions.get::<super::activity::ActorSlot>() {
            slot.set(user.id, &user.username);
        }
        let teams = state.store().teams_of(user.id).await?;
        let principal = Principal { user_id: user.id, role: user.role, teams };
        Ok(Auth { user, principal, method })
    }
}

async fn user_from_jwt(state: &AppState, token: &str) -> ApiResult<User> {
    let claims = state.jwt().verify(token, now_unix()).map_err(|_| ApiError::unauthorized())?;
    let rec = state.store().user(claims.id).await.map_err(|_| ApiError::unauthorized())?;
    if rec.user.token_version != claims.tv {
        return Err(ApiError::unauthorized());
    }
    Ok(rec.user)
}

fn session_cookie(state: &AppState, value: &str, max_age: u64) -> HeaderValue {
    // `Secure` is added once the HTTPS listener lands; the cookie is httpOnly and strict.
    let _ = state;
    HeaderValue::from_str(&format!("{SESSION_COOKIE}={value}; Path=/; HttpOnly; SameSite=Strict; Max-Age={max_age}"))
        .unwrap_or_else(|_| HeaderValue::from_static(""))
}

/// `POST /api/auth`: username/password login. Returns `{"jwt"}` and sets the UI cookie.
pub async fn login(
    State(state): State<AppState>,
    crate::client_ip::ClientIp(origin): crate::client_ip::ClientIp,
    body: Bytes,
) -> ApiResult<Response> {
    let p: AuthenticatePayload = parse_body(&body)?;
    let now = state.mono_secs();
    if !state.login_limiter().check(&format!("u:{}", p.username.to_lowercase()), now)
        || (!origin.is_empty() && !state.login_limiter().check(&format!("ip:{origin}"), now))
    {
        return Err(ApiError::too_many());
    }
    let store = state.store();
    let ldap_on = state.runtime_settings().await.authentication_method == Some(super::ldap::METHOD_LDAP);
    let local = store.user_by_username(&p.username).await;
    let method = match &local {
        Ok(rec) if ldap_on && !super::ldap::uses_local_password(rec) => "ldap",
        Err(_) if ldap_on => "ldap",
        _ => "password",
    };
    let fail = |reason: &str| {
        let (username, origin, reason) = (p.username.clone(), origin.clone(), reason.to_owned());
        async move {
            let _ = store.log_auth(&username, &origin, method, false, &reason).await;
            ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "Invalid credentials", "Invalid credentials")
        }
    };
    let (user, detail) = if method == "ldap" {
        // Directory sign-in (ADR 0006): every account except administrators that have a
        // local password, so the initial admin can never be locked out.
        match super::ldap::sign_in(&state, &p.username, &p.password).await {
            Ok(found) => found,
            Err(super::ldap::Denied::Credentials(reason)) => {
                tracing::info!(username = %p.username, reason, "LDAP sign-in rejected");
                return Err(fail(reason).await);
            }
            Err(super::ldap::Denied::Unavailable(e)) => {
                tracing::warn!(error = %e, "LDAP sign-in failed");
                let _ = store.log_auth(&p.username, &origin, method, false, "directory unavailable").await;
                return Err(ApiError::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "The authentication server is unavailable",
                    "The directory could not be reached; try again later",
                ));
            }
        }
    } else {
        let Ok(rec) = local else {
            // Spend comparable time to avoid username enumeration by timing.
            let _ = crane_auth::password::hash(&p.password);
            return Err(fail("unknown user").await);
        };
        let Some(hash) = rec.password_hash.as_deref() else { return Err(fail("no local password").await) };
        let Some(v) = crane_auth::password::verify(&p.password, hash) else {
            return Err(fail("bad password").await);
        };
        if v.needs_rehash {
            let new_hash = crane_auth::password::hash(&p.password).map_err(ApiError::internal)?;
            // Rehash without revoking sessions: same password, stronger hash.
            sqlx_rehash(&state, rec.user.id, &new_hash).await?;
        }
        (rec.user, String::new())
    };
    let jwt = state.issue_session(&user).await.map_err(ApiError::internal)?;
    let _ = store.log_auth(&user.username, &origin, method, true, &detail).await;
    let mut res = Json(AuthenticateResponse { jwt: jwt.clone() }).into_response();
    res.headers_mut().append(header::SET_COOKIE, session_cookie(&state, &jwt, state.jwt().lifetime_secs()));
    Ok(res)
}

async fn sqlx_rehash(state: &AppState, id: i64, hash: &str) -> ApiResult<()> {
    state.store().replace_password_hash_keep_sessions(id, hash).await?;
    Ok(())
}

/// `POST /api/auth/logout`: revokes every session of the caller and clears the cookie.
pub async fn logout(State(state): State<AppState>, auth: Auth) -> ApiResult<Response> {
    if auth.method != AuthMethod::ApiKey {
        state.store().bump_token_version(auth.user.id).await?;
    }
    let mut res = StatusCode::NO_CONTENT.into_response();
    res.headers_mut().append(header::SET_COOKIE, session_cookie(&state, "", 0));
    Ok(res)
}
