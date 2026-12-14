//! Activity log: every mutating `/api` request is recorded with the authenticated user,
//! method, path (no query string, no body: they may carry secrets) and result.

use std::sync::{Arc, Mutex};

use axum::Json;
use axum::extract::{Query, Request, State};
use axum::http::{HeaderValue, Method, header};
use axum::middleware::Next;
use axum::response::Response;
use crane_store::{ActivityEntry, AuthLogEntry, LogFilter, NewActivity};
use serde::Deserialize;

use super::auth::Auth;
use super::error::ApiResult;
use crate::state::AppState;

/// Filled by the [`Auth`] extractor so the middleware knows who made the request.
#[derive(Debug, Clone, Default)]
pub struct ActorSlot(pub Arc<Mutex<Option<(i64, String)>>>);

impl ActorSlot {
    pub fn set(&self, id: i64, username: &str) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some((id, username.to_owned()));
    }

    fn get(&self) -> Option<(i64, String)> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

fn recorded(method: &Method, path: &str) -> bool {
    let mutating = matches!(*method, Method::POST | Method::PUT | Method::PATCH | Method::DELETE);
    // Logins have their own log (auth_log); OAuth callbacks are GETs anyway.
    mutating && path.starts_with("/api/") && path != "/api/auth" && !path.starts_with("/api/auth/oauth/")
}

/// Environment id from `/api/endpoints/{id}/...` or `endpointId=` in the query.
fn environment_of(path: &str, query: Option<&str>) -> Option<i64> {
    if let Some(rest) = path.strip_prefix("/api/endpoints/")
        && let Some(id) = rest.split('/').next().and_then(|s| s.parse().ok())
    {
        return Some(id);
    }
    query?.split('&').find_map(|kv| kv.strip_prefix("endpointId=")).and_then(|v| v.parse().ok())
}

pub async fn record(State(state): State<AppState>, mut req: Request, next: Next) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_owned();
    if !recorded(&method, &path) {
        return next.run(req).await;
    }
    let env = environment_of(&path, req.uri().query());
    let mcp = req.extensions().get::<crate::mcp::McpOrigin>().is_some();
    let slot = ActorSlot::default();
    req.extensions_mut().insert(slot.clone());
    let res = next.run(req).await;
    let actor = slot.get();
    let entry = NewActivity {
        user_id: actor.as_ref().map(|a| a.0),
        username: actor.map(|a| a.1).unwrap_or_else(|| "anonymous".into()),
        action: if mcp { format!("{method} (mcp)") } else { method.to_string() },
        target: path,
        environment_id: env,
        result: res.status().as_u16().to_string(),
    };
    tokio::spawn(async move {
        if let Err(e) = state.store().log_activity(entry).await {
            tracing::warn!(error = %e, "writing the activity log failed");
        }
    });
    res
}

/// Query of the log endpoints: `before`, `limit` (≤ 1000), `user`, `environmentId`,
/// `since`/`until` (unix seconds), `search`.
#[derive(Debug, Default, Deserialize)]
pub struct Page {
    before: Option<i64>,
    limit: Option<i64>,
    user: Option<String>,
    #[serde(rename = "environmentId")]
    environment_id: Option<i64>,
    since: Option<i64>,
    until: Option<i64>,
    search: Option<String>,
    /// Authentication log: `success` or `failure`.
    result: Option<String>,
}

impl Page {
    fn filter(&self, limit: i64) -> LogFilter {
        let text = |s: &Option<String>| s.as_ref().map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
        LogFilter {
            before: self.before,
            limit,
            user: text(&self.user),
            environment_id: self.environment_id,
            since: self.since,
            until: self.until,
            search: text(&self.search),
            result: text(&self.result).filter(|r| r == "success" || r == "failure"),
        }
    }
}

/// Rows an export may hold.
const EXPORT_MAX: usize = 200_000;

/// `GET /api/crane/activity` (admin).
pub async fn list(
    State(state): State<AppState>,
    auth: Auth,
    Query(p): Query<Page>,
) -> ApiResult<Json<Vec<ActivityEntry>>> {
    auth.require_admin()?;
    let f = p.filter(p.limit.unwrap_or(100).clamp(1, 1000));
    Ok(Json(state.store().activity_filtered(&f).await?))
}

/// `GET /api/crane/auth-log` (admin): sign-in attempts.
pub async fn auth_log(
    State(state): State<AppState>,
    auth: Auth,
    Query(p): Query<Page>,
) -> ApiResult<Json<Vec<AuthLogEntry>>> {
    auth.require_admin()?;
    let f = p.filter(p.limit.unwrap_or(100).clamp(1, 1000));
    Ok(Json(state.store().auth_log(&f).await?))
}

/// A CSV field: quoted when needed, and with a leading `'` when a spreadsheet would
/// read it as a formula.
fn csv_field(s: &str) -> String {
    let s = if s.starts_with(['=', '+', '-', '@', '\t', '\r']) { format!("'{s}") } else { s.to_owned() };
    if s.contains([',', '"', '\n', '\r']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s }
}

fn csv_line(fields: &[&str]) -> String {
    let mut l = fields.iter().map(|f| csv_field(f)).collect::<Vec<_>>().join(",");
    l.push_str("\r\n");
    l
}

fn rfc3339(ts: i64) -> String {
    time::OffsetDateTime::from_unix_timestamp(ts)
        .ok()
        .and_then(|t| t.format(&time::format_description::well_known::Rfc3339).ok())
        .unwrap_or_default()
}

fn csv_response(name: &str, body: String, truncated: bool) -> Response {
    let mut res = Response::new(axum::body::Body::from(body));
    let h = res.headers_mut();
    if truncated {
        h.insert("x-truncated", HeaderValue::from_static("true"));
    }
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/csv; charset=utf-8"));
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{name}\"")) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    res
}

/// `GET /api/crane/activity/export` (admin): the matching activity as CSV.
pub async fn export(State(state): State<AppState>, auth: Auth, Query(p): Query<Page>) -> ApiResult<Response> {
    auth.require_admin()?;
    let mut f = p.filter(crane_store::LOG_MAX_PAGE);
    let names: std::collections::HashMap<i64, String> =
        state.store().environments().await?.into_iter().map(|e| (e.id, e.name)).collect();
    let mut out = csv_line(&["time", "user", "action", "target", "environment_id", "environment", "result"]);
    let mut n = 0;
    let truncated = loop {
        let page = state.store().activity_filtered(&f).await?;
        for a in &page {
            let id = a.environment_id.map(|e| e.to_string()).unwrap_or_default();
            let name = a.environment_id.and_then(|e| names.get(&e).cloned()).unwrap_or_default();
            out.push_str(&csv_line(&[&rfc3339(a.ts), &a.username, &a.action, &a.target, &id, &name, &a.result]));
        }
        n += page.len();
        match page.last() {
            Some(last) if page.len() as i64 == f.limit && n < EXPORT_MAX => f.before = Some(last.id),
            Some(_) if page.len() as i64 == f.limit => break true,
            _ => break false,
        }
    };
    Ok(csv_response("activity.csv", out, truncated))
}

/// `GET /api/crane/auth-log/export` (admin).
pub async fn auth_log_export(State(state): State<AppState>, auth: Auth, Query(p): Query<Page>) -> ApiResult<Response> {
    auth.require_admin()?;
    let mut f = p.filter(crane_store::LOG_MAX_PAGE);
    let mut out = csv_line(&["time", "user", "origin", "method", "result", "reason"]);
    let mut n = 0;
    let truncated = loop {
        let page = state.store().auth_log(&f).await?;
        for a in &page {
            out.push_str(&csv_line(&[&rfc3339(a.ts), &a.username, &a.origin, &a.method, &a.result, &a.reason]));
        }
        n += page.len();
        match page.last() {
            Some(last) if page.len() as i64 == f.limit && n < EXPORT_MAX => f.before = Some(last.id),
            Some(_) if page.len() as i64 == f.limit => break true,
            _ => break false,
        }
    };
    Ok(csv_response("auth-log.csv", out, truncated))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_escaping() {
        assert_eq!(csv_line(&["a", "b,c", "say \"hi\"", "=1+1", ""]), "a,\"b,c\",\"say \"\"hi\"\"\",'=1+1,\r\n");
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
    }

    #[test]
    fn what_is_recorded() {
        assert!(recorded(&Method::POST, "/api/stacks"));
        assert!(recorded(&Method::POST, "/api/auth/logout"));
        assert!(!recorded(&Method::POST, "/api/auth"));
        assert!(!recorded(&Method::GET, "/api/stacks"));
        assert!(!recorded(&Method::DELETE, "/assets/x"));
    }

    #[test]
    fn environment_extraction() {
        assert_eq!(environment_of("/api/endpoints/7/docker/containers/x/start", None), Some(7));
        assert_eq!(environment_of("/api/stacks/3/stop", Some("a=1&endpointId=4")), Some(4));
        assert_eq!(environment_of("/api/users", None), None);
    }
}
