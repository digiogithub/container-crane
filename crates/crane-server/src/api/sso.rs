//! SSO login (GitHub, Google) restricted to pre-authorised emails, and the native
//! admin API for the allow-list (ADR 0006).

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use base64::Engine;
use crane_auth::oauth::{LoginState, ProviderKind};
use crane_auth::sso::{AllowEntry, SsoDecision, decide, normalize_email};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::auth::{Auth, SESSION_COOKIE};
use super::error::{ApiError, ApiResult};
use crate::state::{AppState, now_unix};

const STATE_COOKIE: &str = "crane_oauth";

fn provider_of(state: &AppState, name: &str) -> ApiResult<ProviderKind> {
    let kind = ProviderKind::parse(name).ok_or_else(|| ApiError::not_found("Unknown provider"))?;
    state.provider(kind).ok_or_else(|| ApiError::not_found("Provider not configured"))?;
    Ok(kind)
}

/// `GET /api/crane/auth/providers` (public): enabled providers for the login page.
pub async fn providers(State(state): State<AppState>) -> Json<serde_json::Value> {
    let list: Vec<_> = state
        .providers()
        .iter()
        .map(|p| json!({"id": p.kind.id(), "login_url": format!("/api/auth/oauth/{}/login", p.kind.id())}))
        .collect();
    Json(json!({ "providers": list }))
}

/// `GET /api/auth/oauth/{provider}/login`: redirects to the provider.
pub async fn login(State(state): State<AppState>, Path(name): Path<String>) -> ApiResult<Response> {
    let kind = provider_of(&state, &name)?;
    let provider = state.provider(kind).expect("checked");
    let ls = LoginState::new(kind, now_unix());
    let sealed =
        state.secrets().encrypt(&serde_json::to_vec(&ls).map_err(ApiError::internal)?).map_err(ApiError::internal)?;
    let value = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sealed);
    // Lax: the cookie must come back on the provider's top-level redirect.
    let cookie = format!("{STATE_COOKIE}={value}; Path=/api/auth/oauth; HttpOnly; SameSite=Lax; Max-Age=600");
    let mut res = Redirect::to(&provider.authorize_url(&ls)).into_response();
    res.headers_mut().append(header::SET_COOKIE, HeaderValue::from_str(&cookie).map_err(ApiError::internal)?);
    Ok(res)
}

#[derive(Debug, Deserialize)]
pub struct Callback {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

fn read_state(state: &AppState, headers: &HeaderMap) -> Option<LoginState> {
    let raw =
        headers.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(';')).find_map(
            |kv| {
                let (k, v) = kv.trim().split_once('=')?;
                (k == STATE_COOKIE).then_some(v.to_owned())
            },
        )?;
    let sealed = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(raw).ok()?;
    let plain = state.secrets().decrypt(&sealed).ok()?;
    serde_json::from_slice(&plain).ok()
}

fn finish(location: &str, session: Option<(&str, u64)>) -> Response {
    let mut res = Redirect::to(location).into_response();
    let h = res.headers_mut();
    h.append(
        header::SET_COOKIE,
        HeaderValue::from_static("crane_oauth=; Path=/api/auth/oauth; HttpOnly; SameSite=Lax; Max-Age=0"),
    );
    if let Some((jwt, max_age)) = session
        && let Ok(v) = HeaderValue::from_str(&format!(
            "{SESSION_COOKIE}={jwt}; Path=/; HttpOnly; SameSite=Strict; Max-Age={max_age}"
        ))
    {
        h.append(header::SET_COOKIE, v);
    }
    res
}

/// `GET /api/auth/oauth/{provider}/callback`: completes the login. Unknown emails are
/// rejected and nothing is created.
pub async fn callback(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Query(q): Query<Callback>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let kind = provider_of(&state, &name)?;
    let provider = state.provider(kind).expect("checked").clone();
    let denied = |reason: &str| {
        tracing::info!(provider = kind.id(), reason, "SSO login denied");
        finish(&format!("/login?error={}", if reason == "not authorised" { "sso_denied" } else { "sso_failed" }), None)
    };
    if q.error.is_some() {
        return Ok(denied("provider error"));
    }
    let Some(ls) = read_state(&state, &headers) else { return Ok(denied("missing state")) };
    if ls.provider != kind.id() || ls.expires < now_unix() || q.state.as_deref() != Some(ls.state.as_str()) {
        return Ok(denied("state mismatch"));
    }
    let Some(code) = q.code else { return Ok(denied("missing code")) };
    let identity = match provider.exchange(state.http(), &code, &ls, now_unix()).await {
        Ok(i) => i,
        Err(e) => {
            tracing::warn!(provider = kind.id(), error = %e, "SSO exchange failed");
            return Ok(denied("exchange failed"));
        }
    };
    let emails: Vec<String> = identity.verified_emails.iter().map(|e| normalize_email(e)).collect();
    let entries: Vec<AllowEntry> = state
        .store()
        .sso_identities_for(&emails)
        .await?
        .into_iter()
        .map(|e| AllowEntry {
            email_normalized: e.email_normalized,
            provider: e.provider,
            user_id: e.user_id,
            subject: e.subject,
        })
        .collect();
    let who = emails.first().cloned().unwrap_or_default();
    match decide(&identity, &entries) {
        SsoDecision::Allow { user_id, entry_email, pin_subject } => {
            if let Some(sub) = pin_subject {
                let entry_provider = entries
                    .iter()
                    .find(|e| e.email_normalized == entry_email && e.user_id == user_id)
                    .and_then(|e| e.provider.clone());
                state.store().pin_sso_subject(&entry_email, entry_provider.as_deref(), &sub).await?;
            }
            let user = state.store().user(user_id).await?.user;
            let jwt = state.jwt().issue(&user, now_unix()).map_err(ApiError::internal)?;
            let _ = state.store().log_auth(&user.username, "", kind.id(), true, &entry_email).await;
            Ok(finish("/", Some((&jwt, state.jwt().lifetime_secs()))))
        }
        SsoDecision::Unknown => {
            let _ = state.store().log_auth(&who, "", kind.id(), false, "email not authorised").await;
            Ok(denied("not authorised"))
        }
        SsoDecision::SubjectMismatch => {
            let _ = state.store().log_auth(&who, "", kind.id(), false, "provider subject mismatch").await;
            Ok(denied("subject mismatch"))
        }
    }
}

/// Allow-list entry in the native API.
#[derive(Debug, Serialize, Deserialize)]
pub struct IdentityDto {
    #[serde(default)]
    pub id: i64,
    pub email: String,
    #[serde(default)]
    pub provider: Option<String>,
    pub user_id: i64,
    #[serde(default)]
    pub pinned: bool,
}

/// `GET /api/crane/sso/identities` (admin).
pub async fn list_identities(State(state): State<AppState>, auth: Auth) -> ApiResult<Json<Vec<IdentityDto>>> {
    auth.require_admin()?;
    Ok(Json(
        state
            .store()
            .sso_identities()
            .await?
            .into_iter()
            .map(|e| IdentityDto {
                id: e.id,
                email: e.email_normalized,
                provider: e.provider,
                user_id: e.user_id,
                pinned: e.subject.is_some(),
            })
            .collect(),
    ))
}

/// `POST /api/crane/sso/identities` (admin): pre-authorise an email for an existing user.
pub async fn add_identity(State(state): State<AppState>, auth: Auth, body: Bytes) -> ApiResult<impl IntoResponse> {
    auth.require_admin()?;
    let p: IdentityDto = serde_json::from_slice(&body).map_err(|e| ApiError::bad_request(e.to_string()))?;
    let email = normalize_email(&p.email);
    if !email.contains('@') || email.starts_with('@') || email.ends_with('@') {
        return Err(ApiError::bad_request("Invalid email"));
    }
    if let Some(pr) = &p.provider
        && ProviderKind::parse(pr).is_none()
    {
        return Err(ApiError::bad_request("Unknown provider"));
    }
    state.store().user(p.user_id).await?;
    let e = state.store().add_sso_identity(&email, p.provider.as_deref(), p.user_id).await?;
    Ok((
        StatusCode::CREATED,
        Json(IdentityDto {
            id: e.id,
            email: e.email_normalized,
            provider: e.provider,
            user_id: e.user_id,
            pinned: false,
        }),
    ))
}

/// `DELETE /api/crane/sso/identities/{id}` (admin).
pub async fn delete_identity(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    auth.require_admin()?;
    state.store().delete_sso_identity(id).await?;
    Ok(StatusCode::NO_CONTENT)
}
