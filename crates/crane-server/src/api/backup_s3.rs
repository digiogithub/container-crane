//! Backups to S3-compatible storage (ADR 0013): `/api/backup/s3/{settings,execute,
//! status,backups,restore}`. Field names follow the reference API's S3 backup
//! (`accessKeyID`, `secretAccessKey`, `region`, `bucketName`, `s3CompatibleHost`,
//! `password`, `cronRule`); `enabled`, `prefix`, `pathStyle` and `keepLast` are ours.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{FromRequestParts, Request, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};

use super::auth::Auth;
use super::error::{ApiError, ApiResult};
use crate::backup::RestoreError;
use crate::backup_s3::{self, RunError, Settings, Status, Target, Update};
use crate::s3::S3Error;
use crate::state::{AppState, now_unix};

/// What `GET` returns: never a secret, only whether one is stored.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsView {
    enabled: bool,
    cron_rule: String,
    s3_compatible_host: String,
    region: String,
    bucket_name: String,
    prefix: String,
    #[serde(rename = "accessKeyID")]
    access_key_id: String,
    secret_access_key_set: bool,
    path_style: bool,
    password_set: bool,
    keep_last: u32,
    /// Unix seconds of the next scheduled run.
    next_run: Option<i64>,
}

fn view(s: &Settings) -> SettingsView {
    SettingsView {
        enabled: s.enabled,
        cron_rule: s.cron_rule.clone(),
        s3_compatible_host: s.endpoint.clone(),
        region: s.region.clone(),
        bucket_name: s.bucket.clone(),
        prefix: s.prefix.clone(),
        access_key_id: s.access_key_id.clone(),
        secret_access_key_set: s.secret_key_secret.is_some(),
        path_style: s.path_style,
        password_set: s.password_secret.is_some(),
        keep_last: s.keep_last.unwrap_or(0),
        next_run: backup_s3::next_run(s, now_unix() as i64),
    }
}

/// `PUT`/`POST` body (keys case-insensitive, like every compatible payload); absent fields keep their value, an empty secret keeps the stored one.
#[derive(Debug, Default, Deserialize)]
pub struct SettingsPayload {
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default, rename = "cronrule")]
    cron_rule: Option<String>,
    #[serde(default, rename = "s3compatiblehost", alias = "endpoint")]
    s3_compatible_host: Option<String>,
    #[serde(default)]
    region: Option<String>,
    #[serde(default, rename = "bucketname", alias = "bucket")]
    bucket_name: Option<String>,
    #[serde(default)]
    prefix: Option<String>,
    #[serde(default, rename = "accesskeyid")]
    access_key_id: Option<String>,
    #[serde(default, rename = "secretaccesskey")]
    secret_access_key: Option<String>,
    #[serde(default, rename = "pathstyle")]
    path_style: Option<bool>,
    #[serde(default)]
    password: Option<String>,
    #[serde(default, rename = "removepassword")]
    remove_password: bool,
    #[serde(default, rename = "keeplast")]
    keep_last: Option<u32>,
}

/// `GET /api/backup/s3/settings` (administrators).
pub async fn get_settings(State(state): State<AppState>, auth: Auth) -> ApiResult<Json<SettingsView>> {
    auth.require_admin()?;
    Ok(Json(view(&backup_s3::settings(&state).await.map_err(ApiError::internal)?)))
}

/// `PUT`/`POST /api/backup/s3/settings` (administrators).
pub async fn update_settings(State(state): State<AppState>, auth: Auth, body: Bytes) -> ApiResult<Json<SettingsView>> {
    auth.require_admin()?;
    let p: SettingsPayload = super::error::parse_body(&body)?;
    let u = Update {
        enabled: p.enabled,
        cron_rule: p.cron_rule,
        endpoint: p.s3_compatible_host,
        region: p.region,
        bucket: p.bucket_name,
        prefix: p.prefix,
        access_key_id: p.access_key_id,
        secret_access_key: p.secret_access_key,
        path_style: p.path_style,
        password: p.password,
        remove_password: p.remove_password,
        keep_last: p.keep_last,
    };
    let s = backup_s3::update(&state, u).await.map_err(ApiError::bad_request)?;
    tracing::info!(user = %auth.user.username, enabled = s.enabled, bucket = %s.bucket, "S3 backup settings changed");
    Ok(Json(view(&s)))
}

/// Status as returned by the API: the reference's `Failed`/`TimestampUTC` plus details.
#[derive(Debug, Serialize)]
pub struct StatusView {
    #[serde(rename = "Failed")]
    failed: bool,
    #[serde(rename = "TimestampUTC")]
    timestamp_utc: String,
    #[serde(flatten)]
    status: Status,
    running: bool,
}

fn rfc3339(unix: i64) -> String {
    if unix == 0 {
        return String::new();
    }
    time::OffsetDateTime::from_unix_timestamp(unix)
        .ok()
        .and_then(|t| t.format(&time::format_description::well_known::Rfc3339).ok())
        .unwrap_or_default()
}

fn status_view(state: &AppState, status: Status) -> StatusView {
    StatusView {
        failed: status.time != 0 && !status.ok,
        timestamp_utc: rfc3339(status.time),
        running: state.s3_backup_lock().try_lock().is_err(),
        status,
    }
}

/// `GET /api/backup/s3/status` (administrators): the last run.
pub async fn status(State(state): State<AppState>, auth: Auth) -> ApiResult<Json<StatusView>> {
    auth.require_admin()?;
    let st = backup_s3::status(&state).await;
    Ok(Json(status_view(&state, st)))
}

fn s3_error(e: S3Error) -> ApiError {
    match e {
        S3Error::Config(m) => ApiError::bad_request(m),
        S3Error::NotFound(k) => ApiError::not_found(format!("No backup named {k} in the bucket")),
        e => ApiError::new(StatusCode::BAD_GATEWAY, "The S3 request failed", e.to_string()),
    }
}

fn run_error(e: RunError) -> ApiError {
    match e {
        RunError::Busy => ApiError::conflict("A backup to S3 is already running"),
        RunError::NotConfigured(m) => ApiError::bad_request(format!("S3 backups are not configured: {m}")),
        RunError::S3(e) => s3_error(e),
        RunError::Other(e) => ApiError::internal(format!("{e:#}")),
    }
}

/// `POST /api/backup/s3/execute` (administrators): backs up now with the stored
/// settings (a body, as the reference sends, is ignored).
pub async fn execute(State(state): State<AppState>, auth: Auth) -> ApiResult<Json<StatusView>> {
    auth.require_admin()?;
    let st = backup_s3::run(&state, Some((auth.user.id, auth.user.username.clone()))).await.map_err(run_error)?;
    Ok(Json(status_view(&state, st)))
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveView {
    key: String,
    size: u64,
    last_modified: String,
}

/// `GET /api/backup/s3/backups` (administrators): our archives under the prefix, newest first.
pub async fn list(State(state): State<AppState>, auth: Auth) -> ApiResult<Json<Vec<ArchiveView>>> {
    auth.require_admin()?;
    let s = backup_s3::settings(&state).await.map_err(ApiError::internal)?;
    let bucket = backup_s3::stored_target(&state, &s).await.map_err(run_error)?.bucket().map_err(s3_error)?;
    let list = backup_s3::list_archives(&bucket, &s.prefix).await.map_err(s3_error)?;
    Ok(Json(
        list.into_iter().map(|o| ArchiveView { key: o.key, size: o.size, last_modified: o.last_modified }).collect(),
    ))
}

#[derive(Debug, Default, Deserialize)]
struct RestorePayload {
    /// Object key of the archive.
    #[serde(default, alias = "filename")]
    key: String,
    #[serde(default)]
    password: Option<String>,
    #[serde(default, rename = "s3compatiblehost", alias = "endpoint")]
    s3_compatible_host: Option<String>,
    #[serde(default)]
    region: Option<String>,
    #[serde(default, rename = "bucketname", alias = "bucket")]
    bucket_name: Option<String>,
    #[serde(default, rename = "accesskeyid")]
    access_key_id: Option<String>,
    #[serde(default, rename = "secretaccesskey")]
    secret_access_key: Option<String>,
    #[serde(default, rename = "pathstyle")]
    path_style: Option<bool>,
}

fn nonempty(v: Option<String>) -> Option<String> {
    v.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

/// `POST /api/backup/s3/restore`: downloads `key` and stages it like `POST /api/restore`;
/// the server restarts. On a fresh instance (setup token, window) the connection details
/// come in the body; an administrator of a running instance may restore with the stored
/// settings (body fields override them), replacing all current data.
pub async fn restore(State(state): State<AppState>, req: Request) -> ApiResult<StatusCode> {
    let (mut parts, body) = req.into_parts();
    let body = axum::body::to_bytes(body, 64 * 1024).await.map_err(|e| ApiError::bad_request(e.to_string()))?;
    let p: RestorePayload = super::error::parse_body(&body)?;
    let fresh = state.store().count_admins().await? == 0;
    let (base, stored_password, who) = if fresh {
        super::users::first_start_allowed(&state, &parts.headers).await?;
        (Target::default(), None, "setup".to_owned())
    } else {
        let auth = Auth::from_request_parts(&mut parts, &state).await?;
        auth.require_admin()?;
        let s = backup_s3::settings(&state).await.map_err(ApiError::internal)?;
        let target = match backup_s3::stored_target(&state, &s).await {
            Ok(t) => t,
            Err(RunError::NotConfigured(_)) => Target {
                endpoint: s.endpoint.clone(),
                region: s.region.clone(),
                bucket: s.bucket.clone(),
                access_key_id: s.access_key_id.clone(),
                path_style: s.path_style,
                ..Target::default()
            },
            Err(e) => return Err(run_error(e)),
        };
        let pw = backup_s3::stored_password(&state, &s).await.map_err(ApiError::internal)?;
        (target, pw, auth.user.username)
    };
    let key = p.key.trim().to_owned();
    if key.is_empty() {
        return Err(ApiError::bad_request("The object key of the backup (\"key\") is required"));
    }
    let target = Target {
        endpoint: p.s3_compatible_host.map(|s| s.trim().to_owned()).unwrap_or(base.endpoint),
        region: nonempty(p.region).unwrap_or(base.region),
        bucket: nonempty(p.bucket_name).unwrap_or(base.bucket),
        access_key_id: nonempty(p.access_key_id).unwrap_or(base.access_key_id),
        secret_access_key: p.secret_access_key.filter(|s| !s.is_empty()).unwrap_or(base.secret_access_key),
        path_style: p.path_style.unwrap_or(base.path_style),
    };
    let bucket = target.bucket().map_err(s3_error)?;
    let archive = bucket.get(&key).await.map_err(s3_error)?;
    let password = p.password.filter(|s| !s.is_empty()).or(stored_password);
    crate::backup::stage(&state, archive, password).await.map_err(|e| match e {
        RestoreError::Other(e) => ApiError::internal(format!("{e:#}")),
        e => ApiError::bad_request(e.to_string()),
    })?;
    tracing::warn!(user = %who, bucket = %target.bucket, key = %key, "backup from S3 accepted; restarting to apply it");
    state.request_restart();
    Ok(StatusCode::OK)
}
