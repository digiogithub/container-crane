//! SSO login (GitHub, Google) restricted to pre-authorised emails, and the native
//! admin API for the allow-list (ADR 0006).

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use base64::Engine;
use crane_auth::oauth::{LoginState, ProviderKind};
use crane_auth::sso::{AllowEntry, DomainRule, SsoDecision, decide, match_rule, normalize_email};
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
        .map(|p| {
            json!({
                "id": p.kind.id(),
                "name": p.display_name.clone(),
                "login_url": format!("/api/auth/oauth/{}/login", p.kind.id()),
            })
        })
        .collect();
    Json(json!({ "providers": list }))
}

/// `GET /api/auth/oauth/{provider}/login`: redirects to the provider.
pub async fn login(State(state): State<AppState>, Path(name): Path<String>) -> ApiResult<Response> {
    let kind = provider_of(&state, &name)?;
    let provider = state
        .ready_provider(kind)
        .await
        .map_err(|e| ApiError::new(StatusCode::BAD_GATEWAY, "The identity provider is unreachable", e.to_string()))?;
    let mut ls = LoginState::new(kind, now_unix());
    // Ask GitHub for organisations only when an enabled organisation rule needs them.
    ls.orgs = kind == ProviderKind::GitHub
        && state
            .store()
            .sso_domain_rules()
            .await?
            .iter()
            .any(|r| r.enabled && r.provider == "github" && r.org.is_some());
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
    crate::client_ip::ClientIp(origin): crate::client_ip::ClientIp,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let kind = provider_of(&state, &name)?;
    let provider = match state.ready_provider(kind).await {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!(provider = kind.id(), error = %e, "SSO provider discovery failed");
            return Ok(finish("/login?error=sso_failed", None));
        }
    };
    let denied = |reason: &str| {
        tracing::info!(provider = kind.id(), reason, "SSO login denied");
        let code = match reason {
            "not authorised" => "sso_denied",
            "pending approval" => "sso_pending",
            _ => "sso_failed",
        };
        finish(&format!("/login?error={code}"), None)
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
            let jwt = state.issue_session(&user).await.map_err(ApiError::internal)?;
            let _ = state.store().log_auth(&user.username, &origin, kind.id(), true, &entry_email).await;
            Ok(finish("/", Some((&jwt, state.jwt().lifetime_secs()))))
        }
        SsoDecision::Unknown => {
            // An explicit domain/organisation rule turns the attempt into a request an
            // administrator must approve; nothing is created and no access is granted.
            let rules: Vec<DomainRule> = state
                .store()
                .sso_domain_rules()
                .await?
                .into_iter()
                .map(|r| DomainRule {
                    id: r.id,
                    provider: r.provider,
                    domain: r.domain,
                    org: r.org,
                    enabled: r.enabled,
                })
                .collect();
            if let Some((rule, email)) = match_rule(&identity, &rules) {
                state.store().upsert_sso_pending(&email, kind.id(), &identity.subject, rule.id).await?;
                let _ = state.store().log_auth(&email, &origin, kind.id(), false, "pending approval").await;
                return Ok(denied("pending approval"));
            }
            let _ = state.store().log_auth(&who, &origin, kind.id(), false, "email not authorised").await;
            Ok(denied("not authorised"))
        }
        SsoDecision::SubjectMismatch => {
            let _ = state.store().log_auth(&who, &origin, kind.id(), false, "provider subject mismatch").await;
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

// ---------------------------------------------------------------------------------
// Domain / organisation rules and pending requests (ADR 0006).

#[derive(Debug, Serialize, Deserialize)]
pub struct RuleDto {
    #[serde(default)]
    pub id: i64,
    pub provider: String,
    #[serde(default)]
    pub domain: Option<String>,
    #[serde(default)]
    pub org: Option<String>,
    #[serde(default)]
    pub team_id: Option<i64>,
    #[serde(default)]
    pub enabled: bool,
}

impl From<crane_store::SsoDomainRule> for RuleDto {
    fn from(r: crane_store::SsoDomainRule) -> Self {
        Self { id: r.id, provider: r.provider, domain: r.domain, org: r.org, team_id: r.team_id, enabled: r.enabled }
    }
}

fn valid_label(s: &str) -> bool {
    !s.is_empty() && s.len() <= 253 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
}

async fn rule_from(state: &AppState, id: i64, body: &[u8]) -> ApiResult<crane_store::SsoDomainRule> {
    let p: RuleDto = serde_json::from_slice(body).map_err(|e| ApiError::bad_request(e.to_string()))?;
    let kind = ProviderKind::parse(&p.provider).ok_or_else(|| ApiError::bad_request("Unknown provider"))?;
    let clean =
        |s: Option<String>| s.map(|s| s.trim().trim_start_matches('@').to_lowercase()).filter(|s| !s.is_empty());
    let (domain, org) = (clean(p.domain), clean(p.org));
    match (&domain, &org) {
        (Some(d), None) if valid_label(d) && d.contains('.') => {}
        (None, Some(o)) if kind == ProviderKind::GitHub && valid_label(o) => {}
        (None, Some(_)) => return Err(ApiError::bad_request("Organisation rules are for GitHub only")),
        _ => return Err(ApiError::bad_request("Give either a domain or a GitHub organisation")),
    }
    if let Some(t) = p.team_id {
        state.store().team(t).await?;
    }
    Ok(crane_store::SsoDomainRule {
        id,
        provider: kind.id().into(),
        domain,
        org,
        team_id: p.team_id,
        enabled: p.enabled,
    })
}

/// `GET /api/crane/sso/domain-rules` (admin).
pub async fn list_rules(State(state): State<AppState>, auth: Auth) -> ApiResult<Json<Vec<RuleDto>>> {
    auth.require_admin()?;
    Ok(Json(state.store().sso_domain_rules().await?.into_iter().map(Into::into).collect()))
}

/// `POST /api/crane/sso/domain-rules` (admin): `{provider, domain | org, team_id, enabled}`.
pub async fn create_rule(State(state): State<AppState>, auth: Auth, body: Bytes) -> ApiResult<impl IntoResponse> {
    auth.require_admin()?;
    let r = rule_from(&state, 0, &body).await?;
    Ok((StatusCode::CREATED, Json(RuleDto::from(state.store().put_sso_domain_rule(&r).await?))))
}

/// `PUT /api/crane/sso/domain-rules/{id}` (admin).
pub async fn update_rule(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<Json<RuleDto>> {
    auth.require_admin()?;
    state.store().sso_domain_rule(id).await?;
    let r = rule_from(&state, id, &body).await?;
    Ok(Json(state.store().put_sso_domain_rule(&r).await?.into()))
}

/// `DELETE /api/crane/sso/domain-rules/{id}` (admin): pending requests of the rule go too.
pub async fn delete_rule(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    auth.require_admin()?;
    state.store().delete_sso_domain_rule(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Serialize)]
pub struct PendingDto {
    id: i64,
    email: String,
    provider: String,
    rule_id: i64,
    requested_at: i64,
    last_seen: i64,
}

/// `GET /api/crane/sso/pending` (admin): sign-ins awaiting approval.
pub async fn list_pending(State(state): State<AppState>, auth: Auth) -> ApiResult<Json<Vec<PendingDto>>> {
    auth.require_admin()?;
    Ok(Json(
        state
            .store()
            .sso_pending()
            .await?
            .into_iter()
            .map(|p| PendingDto {
                id: p.id,
                email: p.email_normalized,
                provider: p.provider,
                rule_id: p.rule_id,
                requested_at: p.requested_at,
                last_seen: p.last_seen,
            })
            .collect(),
    ))
}

#[derive(Debug, Default, Deserialize)]
struct ApproveDto {
    #[serde(default)]
    username: Option<String>,
}

/// `POST /api/crane/sso/pending/{id}/approve` (admin) `{username?}`: creates a standard
/// user without a password (default username: the email), authorises the email for the
/// provider with the subject already pinned, and adds the user to the rule's team. The
/// user still has no environment access until an administrator grants it.
pub async fn approve_pending(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<impl IntoResponse> {
    auth.require_admin()?;
    let p = state.store().sso_pending_one(id).await?;
    let req: ApproveDto = if body.iter().all(u8::is_ascii_whitespace) {
        ApproveDto::default()
    } else {
        serde_json::from_slice(&body).map_err(|e| ApiError::bad_request(e.to_string()))?
    };
    let username =
        req.username.map(|u| u.trim().to_owned()).filter(|u| !u.is_empty()).unwrap_or(p.email_normalized.clone());
    let rule = state.store().sso_domain_rule(p.rule_id).await?;
    let user = state
        .store()
        .create_user(crane_store::NewUser {
            id: None,
            username,
            password_hash: None,
            role: crane_core::model::GlobalRole::User,
        })
        .await?;
    let result = async {
        state.store().add_sso_identity(&p.email_normalized, Some(&p.provider), user.id).await?;
        state.store().pin_sso_subject(&p.email_normalized, Some(&p.provider), &p.subject).await?;
        if let Some(t) = rule.team_id {
            state.store().add_team_member(t, user.id, false).await?;
        }
        state.store().delete_sso_pending(id).await?;
        Ok::<_, crane_store::StoreError>(())
    }
    .await;
    if let Err(e) = result {
        let _ = state.store().delete_user(user.id).await;
        return Err(e.into());
    }
    Ok((StatusCode::CREATED, Json(json!({"user_id": user.id, "username": user.username}))))
}

/// `DELETE /api/crane/sso/pending/{id}` (admin): rejects a request (a later sign-in
/// matching a rule asks again).
pub async fn reject_pending(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    auth.require_admin()?;
    state.store().delete_sso_pending(id).await?;
    Ok(StatusCode::NO_CONTENT)
}
