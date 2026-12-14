//! Service webhooks (`/api/webhooks`) and `PUT /api/endpoints/{id}/forceupdateservice`.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use crane_compat::webhooks::{SERVICE, Webhook, WebhookCreate, WebhookFilters, WebhookUpdate};
use crane_core::ownership::kind;
use crane_core::rbac::Permission;
use serde_json::Value;

use super::auth::Auth;
use super::environments::access;
use super::error::{ApiError, ApiResult, parse_body};
use super::ownership as own;
use crate::state::AppState;

fn dto(w: crane_store::Webhook) -> Webhook {
    Webhook {
        id: w.id,
        token: w.token,
        resource_id: w.resource_id,
        endpoint_id: w.environment_id,
        registry_id: w.registry_id,
        kind: w.kind,
    }
}

/// Docker environment the caller may operate services on; ownership checked for
/// restricted users when `service` is given.
async fn operable(state: &AppState, auth: &Auth, env_id: i64, service: Option<&str>) -> ApiResult<()> {
    let env = state.store().environment(env_id).await.map_err(|_| ApiError::bad_request("Unknown environment"))?;
    if !env.kind.is_docker() {
        return Err(ApiError::bad_request("Not a Docker environment"));
    }
    let acc = access(state, auth, &env).await?;
    if !acc.allows(Permission::Operate) {
        return Err(ApiError::forbidden("Missing permission to update services"));
    }
    if let Some(svc) = service
        && acc.ownership_restricted
        && !acc.admin
    {
        let (client, addr) = state.engine(&env).await.map_err(|e| ApiError::bad_request(e.to_string()))?;
        let viewer = own::Viewer::load(state, auth, &env).await?;
        own::check_item(&viewer, &client, &addr, kind::SERVICE, svc).await?;
    }
    Ok(())
}

#[derive(Debug, serde::Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    filters: Option<String>,
}

/// `GET /api/webhooks?filters=`: webhooks of environments the caller can reach.
pub async fn list(
    State(state): State<AppState>,
    auth: Auth,
    Query(q): Query<ListQuery>,
) -> ApiResult<Json<Vec<Webhook>>> {
    let f: WebhookFilters = match q.filters.as_deref().filter(|s| !s.is_empty()) {
        Some(s) => parse_body(s.as_bytes())?,
        None => WebhookFilters::default(),
    };
    let mut out = Vec::new();
    for w in state.store().webhooks().await? {
        if f.resourceid.as_ref().is_some_and(|r| *r != w.resource_id)
            || f.endpointid.is_some_and(|e| e != w.environment_id)
        {
            continue;
        }
        if !auth.principal.is_admin() {
            let Ok(env) = state.store().environment(w.environment_id).await else { continue };
            if !access(&state, &auth, &env).await?.has_any() {
                continue;
            }
        }
        out.push(dto(w));
    }
    Ok(Json(out))
}

/// `POST /api/webhooks`.
pub async fn create(State(state): State<AppState>, auth: Auth, body: Bytes) -> ApiResult<Json<Webhook>> {
    let p: WebhookCreate = parse_body(&body)?;
    if p.webhooktype != SERVICE {
        return Err(ApiError::bad_request("Only service webhooks (WebhookType 1) are supported"));
    }
    if p.resourceid.trim().is_empty() {
        return Err(ApiError::bad_request("ResourceID is required"));
    }
    operable(&state, &auth, p.endpointid, Some(&p.resourceid)).await?;
    if p.registryid > 0 {
        state.store().registry(p.registryid).await.map_err(|_| ApiError::bad_request("Unknown registry"))?;
    }
    let w = crane_store::Webhook {
        id: 0,
        token: uuid::Uuid::new_v4().to_string(),
        resource_id: p.resourceid,
        environment_id: p.endpointid,
        registry_id: p.registryid,
        kind: SERVICE,
    };
    let w = state.store().create_webhook(&w).await.map_err(|e| match e {
        crane_store::StoreError::Conflict(_) => {
            ApiError::new(StatusCode::CONFLICT, "A webhook for this service already exists", "")
        }
        e => e.into(),
    })?;
    Ok(Json(dto(w)))
}

/// `PUT /api/webhooks/{id}`: changes the registry used for pulls.
pub async fn update(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<Json<Webhook>> {
    let p: WebhookUpdate = parse_body(&body)?;
    let w = state.store().webhook(id).await?;
    operable(&state, &auth, w.environment_id, Some(&w.resource_id)).await?;
    if p.registryid > 0 {
        state.store().registry(p.registryid).await.map_err(|_| ApiError::bad_request("Unknown registry"))?;
    }
    Ok(Json(dto(state.store().set_webhook_registry(id, p.registryid).await?)))
}

/// `DELETE /api/webhooks/{id}`.
pub async fn delete(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    let w = state.store().webhook(id).await?;
    operable(&state, &auth, w.environment_id, Some(&w.resource_id)).await?;
    state.store().delete_webhook(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, serde::Deserialize)]
pub struct ExecuteQuery {
    #[serde(default)]
    tag: Option<String>,
}

fn valid_tag(t: &str) -> bool {
    !t.is_empty()
        && t.len() <= 128
        && t.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
        && !t.starts_with(['.', '-'])
}

/// `POST /api/webhooks/{token}?tag=` (no authentication: the token is the secret):
/// redeploys the service, pulling its image again (with `tag`, a new tag of it).
pub async fn execute(
    State(state): State<AppState>,
    Path(token): Path<String>,
    Query(q): Query<ExecuteQuery>,
) -> ApiResult<StatusCode> {
    let not_found = || ApiError::not_found("No webhook for this token");
    if uuid::Uuid::parse_str(&token).is_err() {
        return Err(not_found());
    }
    let w = state.store().webhook_by_token(&token.to_ascii_lowercase()).await.map_err(|_| not_found())?;
    if let Some(t) = &q.tag
        && !valid_tag(t)
    {
        return Err(ApiError::bad_request("Invalid tag"));
    }
    let env = state.store().environment(w.environment_id).await?;
    let (client, addr) = state.engine(&env).await.map_err(|e| ApiError::bad_request(e.to_string()))?;
    tracing::info!(webhook = w.id, service = %w.resource_id, "service webhook");
    super::docker_extra::force_update_service(
        &state,
        &client,
        &addr,
        &w.resource_id,
        true,
        q.tag.as_deref(),
        w.registry_id,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
struct ForceUpdate {
    serviceid: String,
    #[serde(default)]
    pullimage: bool,
}

/// `PUT /api/endpoints/{id}/forceupdateservice` `{serviceID, pullImage}`.
pub async fn force_update(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let p: ForceUpdate = parse_body(&body)?;
    operable(&state, &auth, id, Some(&p.serviceid)).await?;
    let env = state.store().environment(id).await?;
    let (client, addr) = state.engine(&env).await.map_err(|e| ApiError::bad_request(e.to_string()))?;
    let r =
        super::docker_extra::force_update_service(&state, &client, &addr, &p.serviceid, p.pullimage, None, 0).await?;
    Ok(Json(r))
}

#[cfg(test)]
mod tests {
    #[test]
    fn tags() {
        for ok in ["1.2.3", "latest", "v2_rc-1"] {
            assert!(super::valid_tag(ok), "{ok}");
        }
        for bad in ["", "-x", ".x", "a/b", "a:b", "a b"] {
            assert!(!super::valid_tag(bad), "{bad}");
        }
    }
}
