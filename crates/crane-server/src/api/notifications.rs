//! Notification centre (ADR 0016): `/api/crane/notifications` for every user (scoped
//! to the environments they can access; environment-less ones for administrators) and
//! `/api/crane/notification-channels` (outbound webhooks, administrators).

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use crane_store::{
    NewNotificationChannel, Notification, NotificationChannel, NotificationFilter, NotificationLevel, NotificationScope,
};
use serde::{Deserialize, Serialize};

use super::auth::Auth;
use super::error::{ApiError, ApiResult};
use crate::notify;
use crate::state::{AppState, now_unix};

/// Largest page of `GET /api/crane/notifications`.
const PAGE_MAX: i64 = 200;

async fn scope(state: &AppState, auth: &Auth) -> ApiResult<NotificationScope> {
    if auth.principal.is_admin() {
        return Ok(NotificationScope::All);
    }
    let envs = super::environments::visible(state, auth).await?;
    Ok(NotificationScope::Environments(envs.into_iter().map(|e| e.id).collect()))
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationDto {
    id: i64,
    /// Unix seconds.
    time: i64,
    level: NotificationLevel,
    kind: String,
    title: String,
    message: String,
    environment_id: Option<i64>,
    environment_name: Option<String>,
    link: Option<String>,
    read: bool,
}

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    before: Option<i64>,
    limit: Option<i64>,
    unread: Option<bool>,
    /// Minimum level: `info`, `warning` or `error`.
    level: Option<String>,
}

/// `GET /api/crane/notifications?before=&limit=&unread=true&level=`: newest first.
pub async fn list(
    State(state): State<AppState>,
    auth: Auth,
    Query(q): Query<ListQuery>,
) -> ApiResult<Json<Vec<NotificationDto>>> {
    let min_level = match q.level.as_deref().map(str::trim).filter(|l| !l.is_empty()) {
        None => None,
        Some(l) => Some(NotificationLevel::parse(l).ok_or_else(|| ApiError::bad_request("Invalid level"))?),
    };
    let scope = scope(&state, &auth).await?;
    let f = NotificationFilter {
        before: q.before,
        limit: q.limit.unwrap_or(50).clamp(1, PAGE_MAX),
        unread_for: q.unread.unwrap_or(false).then_some(auth.user.id),
        min_level,
    };
    let rows = state.store().notifications(&scope, &f).await?;
    let mark = state.store().notification_read_mark(auth.user.id).await?;
    let names: HashMap<i64, String> = state.store().environments().await?.into_iter().map(|e| (e.id, e.name)).collect();
    Ok(Json(rows.into_iter().map(|n| dto(n, mark, &names)).collect()))
}

fn dto(n: Notification, mark: i64, names: &HashMap<i64, String>) -> NotificationDto {
    NotificationDto {
        id: n.id,
        time: n.ts,
        level: n.level,
        kind: n.kind,
        title: n.title,
        message: n.message,
        environment_name: n.environment_id.and_then(|e| names.get(&e).cloned()),
        environment_id: n.environment_id,
        link: n.link,
        read: n.id <= mark,
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UnreadDto {
    unread: i64,
    last_read_id: i64,
}

/// `GET /api/crane/notifications/unread-count`.
pub async fn unread_count(State(state): State<AppState>, auth: Auth) -> ApiResult<Json<UnreadDto>> {
    let scope = scope(&state, &auth).await?;
    let unread = state.store().unread_notifications(&scope, auth.user.id).await?;
    let last_read_id = state.store().notification_read_mark(auth.user.id).await?;
    Ok(Json(UnreadDto { unread, last_read_id }))
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadPayload {
    /// Marks everything up to this id read; absent: everything so far.
    up_to: Option<i64>,
}

/// `POST /api/crane/notifications/read` `{"upTo": id}` (or `{}` for all).
pub async fn mark_read(
    State(state): State<AppState>,
    auth: Auth,
    body: Option<Json<ReadPayload>>,
) -> ApiResult<Json<UnreadDto>> {
    let p = body.map(|b| b.0).unwrap_or_default();
    let last_read_id = state.store().mark_notifications_read(auth.user.id, p.up_to).await?;
    let scope = scope(&state, &auth).await?;
    let unread = state.store().unread_notifications(&scope, auth.user.id).await?;
    Ok(Json(UnreadDto { unread, last_read_id }))
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelDto {
    id: i64,
    name: String,
    /// Masked: scheme and host only (the path usually carries a token).
    url: String,
    format: String,
    min_level: NotificationLevel,
    kinds: Vec<String>,
    enabled: bool,
    last_delivery_at: Option<i64>,
    last_delivery_ok: Option<bool>,
    last_error: String,
}

impl From<NotificationChannel> for ChannelDto {
    fn from(c: NotificationChannel) -> Self {
        Self {
            id: c.id,
            name: c.name,
            url: c.url_hint,
            format: c.format,
            min_level: c.min_level,
            kinds: c.kinds,
            enabled: c.enabled,
            last_delivery_at: c.last_delivery_at,
            last_delivery_ok: c.last_delivery_ok,
            last_error: c.last_error,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelPayload {
    name: Option<String>,
    /// Required on create; empty or absent on update keeps the stored one.
    url: Option<String>,
    format: Option<String>,
    min_level: Option<NotificationLevel>,
    kinds: Option<Vec<String>>,
    enabled: Option<bool>,
}

/// `GET /api/crane/notification-channels` (admin).
pub async fn list_channels(State(state): State<AppState>, auth: Auth) -> ApiResult<Json<Vec<ChannelDto>>> {
    auth.require_admin()?;
    Ok(Json(state.store().notification_channels().await?.into_iter().map(Into::into).collect()))
}

fn parse_url(raw: &str) -> ApiResult<url::Url> {
    let u = url::Url::parse(raw.trim()).map_err(|_| ApiError::bad_request("Invalid URL"))?;
    if !matches!(u.scheme(), "http" | "https") || u.host_str().is_none_or(str::is_empty) {
        return Err(ApiError::bad_request("The URL must be http:// or https:// with a host"));
    }
    if !u.username().is_empty() || u.password().is_some() {
        // Kept out on purpose: put credentials in the path or query instead.
        return Err(ApiError::bad_request("Credentials in the URL are not supported"));
    }
    Ok(u)
}

/// Validates `p` over `current` (update) or defaults (create); stores a new URL secret
/// when a URL is given. Returns the record and the secret it replaces.
async fn merge(
    state: &AppState,
    p: ChannelPayload,
    current: Option<&NotificationChannel>,
) -> ApiResult<(NewNotificationChannel, Option<i64>)> {
    let name = p.name.map(|n| n.trim().to_owned()).or_else(|| current.map(|c| c.name.clone())).unwrap_or_default();
    if name.is_empty() || name.len() > 100 {
        return Err(ApiError::bad_request("A name of 1 to 100 characters is required"));
    }
    let format = p.format.or_else(|| current.map(|c| c.format.clone())).unwrap_or_else(|| "generic".into());
    if !notify::FORMATS.contains(&format.as_str()) {
        return Err(ApiError::bad_request("Format must be generic, slack, discord or google_chat"));
    }
    let min_level = p.min_level.or(current.map(|c| c.min_level)).unwrap_or(NotificationLevel::Warning);
    let kinds: Vec<String> = match p.kinds {
        Some(k) => {
            let mut k: Vec<String> = k.into_iter().map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect();
            k.sort();
            k.dedup();
            if k.len() > 50 || k.iter().any(|s| s.len() > 64) {
                return Err(ApiError::bad_request("Too many or too long kinds"));
            }
            k
        }
        None => current.map(|c| c.kinds.clone()).unwrap_or_default(),
    };
    let enabled = p.enabled.or(current.map(|c| c.enabled)).unwrap_or(true);
    let (url_secret, url_hint, obsolete) = match (p.url.as_deref().map(str::trim).filter(|u| !u.is_empty()), current) {
        (Some(raw), _) => {
            let u = parse_url(raw)?;
            let ct = state.secrets().encrypt(u.as_str().as_bytes()).map_err(ApiError::internal)?;
            let id = state.store().put_secret("notification_channel_url", &ct).await?;
            (id, notify::url_hint(&u), current.map(|c| c.url_secret))
        }
        (None, Some(c)) => (c.url_secret, c.url_hint.clone(), None),
        (None, None) => return Err(ApiError::bad_request("A URL is required")),
    };
    Ok((NewNotificationChannel { name, url_secret, url_hint, format, min_level, kinds, enabled }, obsolete))
}

/// `POST /api/crane/notification-channels` (admin).
pub async fn create_channel(
    State(state): State<AppState>,
    auth: Auth,
    Json(p): Json<ChannelPayload>,
) -> ApiResult<impl IntoResponse> {
    auth.require_admin()?;
    let (new, _) = merge(&state, p, None).await?;
    match state.store().create_notification_channel(&new).await {
        Ok(c) => Ok((StatusCode::CREATED, Json(ChannelDto::from(c)))),
        Err(e) => {
            state.store().delete_secret(new.url_secret).await?;
            Err(e.into())
        }
    }
}

/// `PUT /api/crane/notification-channels/{id}` (admin): partial update.
pub async fn update_channel(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    Json(p): Json<ChannelPayload>,
) -> ApiResult<Json<ChannelDto>> {
    auth.require_admin()?;
    let current = state.store().notification_channel(id).await?;
    let (new, obsolete) = merge(&state, p, Some(&current)).await?;
    match state.store().update_notification_channel(id, &new).await {
        Ok(c) => {
            if let Some(old) = obsolete {
                state.store().delete_secret(old).await?;
            }
            Ok(Json(c.into()))
        }
        Err(e) => {
            if new.url_secret != current.url_secret {
                state.store().delete_secret(new.url_secret).await?;
            }
            Err(e.into())
        }
    }
}

/// `DELETE /api/crane/notification-channels/{id}` (admin).
pub async fn delete_channel(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    auth.require_admin()?;
    let c = state.store().notification_channel(id).await?;
    state.store().delete_notification_channel(id).await?;
    state.store().delete_secret(c.url_secret).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TestResult {
    ok: bool,
    error: String,
    channel: ChannelDto,
}

/// `POST /api/crane/notification-channels/{id}/test` (admin): sends a test message now
/// (whatever the channel's level, kinds and enabled state) and reports the outcome.
pub async fn test_channel(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> ApiResult<Json<TestResult>> {
    auth.require_admin()?;
    let c = state.store().notification_channel(id).await?;
    let n = Notification {
        id: 0,
        ts: now_unix() as i64,
        level: NotificationLevel::Info,
        kind: notify::kinds::TEST.into(),
        title: "Test notification from container-crane".into(),
        message: format!("Sent by {} to check the channel {:?}.", auth.user.username, c.name),
        environment_id: None,
        link: Some("/settings?tab=notifications".into()),
    };
    let result = notify::deliver(&state, &c, &n, None).await;
    let channel = state.store().notification_channel(id).await?.into();
    Ok(Json(TestResult { ok: result.is_ok(), error: result.err().unwrap_or_default(), channel }))
}
