//! `POST /api/backup` and `POST /api/restore` (ADR 0013).

use axum::body::{Body, Bytes};
use axum::extract::{Multipart, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;
use serde::Deserialize;

use super::auth::Auth;
use super::error::{ApiError, ApiResult};
use crate::backup::RestoreError;
use crate::state::AppState;

#[derive(Debug, Default, Deserialize)]
struct BackupPayload {
    #[serde(default, alias = "Password")]
    password: String,
}

/// `POST /api/backup` (administrators): `{"password": ""}` → archive download.
pub async fn backup(State(state): State<AppState>, auth: Auth, body: Bytes) -> ApiResult<Response> {
    auth.require_admin()?;
    let p: BackupPayload = if body.is_empty() { BackupPayload::default() } else { super::error::parse_body(&body)? };
    let password = (!p.password.is_empty()).then_some(p.password.as_str());
    let bytes = crate::backup::create(&state, password).await.map_err(ApiError::internal)?;
    let stamp = crate::backup::time_stamp();
    let name = if password.is_some() {
        format!("crane-backup-{stamp}.tar.gz.enc")
    } else {
        format!("crane-backup-{stamp}.tar.gz")
    };
    tracing::info!(user = %auth.user.username, encrypted = password.is_some(), size = bytes.len(), "backup downloaded");
    let mut res = Response::new(Body::from(bytes));
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/x-gzip"));
    h.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&format!("attachment; filename={name}")).map_err(ApiError::internal)?,
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(res)
}

/// `POST /api/restore`: multipart `file` (+ `password`), on a fresh instance only
/// (no administrator, setup window open, setup token). The server restarts.
pub async fn restore(State(state): State<AppState>, headers: HeaderMap, mut form: Multipart) -> ApiResult<StatusCode> {
    super::users::first_start_allowed(&state, &headers).await?;
    let (mut file, mut password) = (None, None);
    while let Some(field) = form.next_field().await.map_err(|e| ApiError::bad_request(e.body_text()))? {
        match field.name().unwrap_or_default().to_ascii_lowercase().as_str() {
            "file" => file = Some(field.bytes().await.map_err(|e| ApiError::bad_request(e.body_text()))?.to_vec()),
            "password" => password = Some(field.text().await.map_err(|e| ApiError::bad_request(e.body_text()))?),
            _ => {}
        }
    }
    let file = file
        .filter(|f| !f.is_empty())
        .ok_or_else(|| ApiError::bad_request("The backup (part \"file\") is required"))?;
    crate::backup::stage(&state, file, password).await.map_err(|e| match e {
        RestoreError::Other(e) => ApiError::internal(format!("{e:#}")),
        e => ApiError::bad_request(e.to_string()),
    })?;
    tracing::warn!("backup accepted; restarting to apply it");
    state.request_restart();
    Ok(StatusCode::OK)
}
