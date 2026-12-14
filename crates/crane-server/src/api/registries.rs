//! `/api/registries`: stored registry credentials, used for engine pulls and compose.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use crane_compat::registries::{Registry, RegistryPayload, registry_type};
use crane_store::{NewRegistry, RegistryRecord};

use super::auth::Auth;
use super::error::{ApiError, ApiResult, parse_body};
use crate::state::AppState;

fn dto(r: &RegistryRecord) -> Registry {
    Registry {
        id: r.id,
        kind: r.kind,
        name: r.name.clone(),
        url: r.url.clone(),
        base_url: r.base_url.clone(),
        authentication: r.password_secret.is_some(),
        username: r.username.clone(),
    }
}

/// `GET /api/registries` (any authenticated user; no secrets).
pub async fn list(State(state): State<AppState>, _auth: Auth) -> ApiResult<Json<Vec<Registry>>> {
    Ok(Json(state.store().registries().await?.iter().map(dto).collect()))
}

/// `GET /api/registries/{id}`.
pub async fn get(State(state): State<AppState>, _auth: Auth, Path(id): Path<i64>) -> ApiResult<Json<Registry>> {
    Ok(Json(dto(&state.store().registry(id).await?)))
}

/// Merges a payload over `current` (or defaults) and stores the password secret.
async fn build(
    state: &AppState,
    p: RegistryPayload,
    current: Option<&RegistryRecord>,
) -> ApiResult<(NewRegistry, Option<i64>)> {
    let kind = p.kind.or(current.map(|c| c.kind)).unwrap_or(registry_type::CUSTOM);
    if !(1..=8).contains(&kind) {
        return Err(ApiError::bad_request("Invalid registry type"));
    }
    let name = p.name.or(current.map(|c| c.name.clone())).unwrap_or_default().trim().to_owned();
    if name.is_empty() {
        return Err(ApiError::bad_request("Name is required"));
    }
    let mut url = p.url.or(current.map(|c| c.url.clone())).unwrap_or_default().trim().to_owned();
    if url.is_empty() {
        url = match kind {
            registry_type::DOCKER_HUB => "docker.io".into(),
            registry_type::GITHUB => "ghcr.io".into(),
            registry_type::QUAY => "quay.io".into(),
            _ => return Err(ApiError::bad_request("URL is required")),
        };
    }
    if url.chars().any(char::is_whitespace) {
        return Err(ApiError::bad_request("Invalid URL"));
    }
    let auth = p.authentication.unwrap_or_else(|| {
        p.password.as_deref().is_some_and(|s| !s.is_empty()) || current.is_some_and(|c| c.password_secret.is_some())
    });
    let username =
        if auth { p.username.or(current.map(|c| c.username.clone())).unwrap_or_default() } else { String::new() };
    let old_secret = current.and_then(|c| c.password_secret);
    let (secret, obsolete) = match (auth, p.password.filter(|s| !s.is_empty())) {
        (false, _) => (None, old_secret),
        (true, Some(pw)) => {
            let ct = state.secrets().encrypt(pw.as_bytes()).map_err(ApiError::internal)?;
            (Some(state.store().put_secret("registry_password", &ct).await?), old_secret)
        }
        (true, None) if old_secret.is_some() => (old_secret, None),
        (true, None) => return Err(ApiError::bad_request("Password is required when authentication is enabled")),
    };
    let base_url = p.baseurl.or(current.map(|c| c.base_url.clone())).unwrap_or_default();
    Ok((NewRegistry { id: None, name, kind, url, base_url, username, password_secret: secret }, obsolete))
}

/// `POST /api/registries` (admin).
pub async fn create(State(state): State<AppState>, auth: Auth, body: Bytes) -> ApiResult<Json<Registry>> {
    auth.require_admin()?;
    let (new, _) = build(&state, parse_body(&body)?, None).await?;
    let secret = new.password_secret;
    match state.store().create_registry(new).await {
        Ok(r) => Ok(Json(dto(&r))),
        Err(e) => {
            if let Some(s) = secret {
                state.store().delete_secret(s).await?;
            }
            Err(e.into())
        }
    }
}

/// `PUT /api/registries/{id}` (admin).
pub async fn update(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<Json<Registry>> {
    auth.require_admin()?;
    let current = state.store().registry(id).await?;
    let (new, obsolete) = build(&state, parse_body(&body)?, Some(&current)).await?;
    let r = state.store().update_registry(id, new).await?;
    if let Some(s) = obsolete {
        state.store().delete_secret(s).await?;
    }
    Ok(Json(dto(&r)))
}

/// `DELETE /api/registries/{id}` (admin).
pub async fn delete(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    auth.require_admin()?;
    let current = state.store().registry(id).await?;
    state.store().delete_registry(id).await?;
    if let Some(s) = current.password_secret {
        state.store().delete_secret(s).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// For `POST /images/create`: the `X-Registry-Auth` to send. An upstream-style
/// `{"registryId": N}` reference is resolved to registry N's credentials; with no header,
/// credentials are picked by the image's registry host. Other headers pass unchanged.
pub async fn pull_auth(state: &AppState, image: &str, header: Option<&str>) -> ApiResult<Option<String>> {
    use crane_docker::registry::{find_for_image, registry_id_reference, x_registry_auth};
    match header {
        Some(h) => match registry_id_reference(h) {
            Some(0) => Ok(None),
            Some(id) => {
                let r = state.store().registry(id).await.map_err(|_| ApiError::bad_request("Unknown registry"))?;
                Ok(state.registry_auth(&r).await.map_err(ApiError::internal)?.map(|a| x_registry_auth(&a)))
            }
            None => Ok(Some(h.to_owned())),
        },
        None => {
            let auths = state.registry_auths().await.map_err(ApiError::internal)?;
            Ok(find_for_image(&auths, image).map(x_registry_auth))
        }
    }
}
