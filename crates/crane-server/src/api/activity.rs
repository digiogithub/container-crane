//! Activity log: every mutating `/api` request is recorded with the authenticated user,
//! method, path (no query string, no body: they may carry secrets) and result.

use std::sync::{Arc, Mutex};

use axum::Json;
use axum::extract::{Query, Request, State};
use axum::http::Method;
use axum::middleware::Next;
use axum::response::Response;
use crane_store::{ActivityEntry, NewActivity};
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

#[derive(Debug, Deserialize)]
pub struct Page {
    before: Option<i64>,
    limit: Option<i64>,
}

/// `GET /api/crane/activity?before=&limit=` (admin).
pub async fn list(
    State(state): State<AppState>,
    auth: Auth,
    Query(p): Query<Page>,
) -> ApiResult<Json<Vec<ActivityEntry>>> {
    auth.require_admin()?;
    Ok(Json(state.store().activity(p.before, p.limit.unwrap_or(100)).await?))
}

#[cfg(test)]
mod tests {
    use super::*;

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
