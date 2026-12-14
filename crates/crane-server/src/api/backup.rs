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
    let stamp = time_stamp();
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

fn time_stamp() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    // Civil date from days since the epoch (proleptic Gregorian).
    let (days, rem) = ((secs / 86_400) as i64, secs % 86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}_{:02}-{:02}-{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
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

#[cfg(test)]
mod tests {
    #[test]
    fn stamp_shape() {
        let s = super::time_stamp();
        assert_eq!(s.len(), 19, "{s}");
        assert!(s.starts_with("20"));
    }
}
