//! `/api/registries`: stored registry credentials, used for engine pulls and compose.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use crane_compat::registries::{Registry, RegistryPayload, registry_type};
use crane_core::model::Environment;
use crane_core::rbac::Permission;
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
        registry_accesses: Default::default(),
    }
}

/// `GET /api/registries` (any authenticated user; no secrets).
pub async fn list(State(state): State<AppState>, auth: Auth) -> ApiResult<Json<Vec<Registry>>> {
    let access = accesses_view(&state, &auth).await?;
    Ok(Json(state.store().registries().await?.iter().map(|r| with_access(dto(r), &access)).collect()))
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

/// On whose behalf registry credentials are used.
pub enum RegistryUser<'a> {
    /// The server itself (service webhooks): every registry.
    System,
    /// A user: registries they may use on the environment.
    User(&'a Auth),
    /// Nobody in particular (a stack whose deployer is gone): unrestricted registries only.
    Nobody,
}

/// Registries usable on `env`: a registry with access rows for the environment is
/// limited to the users and teams listed there (administrators and environment
/// administrators always pass); one without rows is usable by anyone holding
/// `RegistryUse` (ADR 0007).
pub async fn usable(state: &AppState, env: &Environment, who: RegistryUser<'_>) -> ApiResult<Vec<RegistryRecord>> {
    let all = state.store().registries().await?;
    let viewer = match who {
        RegistryUser::System => return Ok(all),
        RegistryUser::User(auth) => {
            let acc = super::environments::access(state, auth, env).await?;
            if acc.admin || acc.allows(Permission::EnvironmentManage) {
                return Ok(all);
            }
            if !acc.allows(Permission::RegistryUse) {
                return Ok(vec![]);
            }
            Some(auth)
        }
        RegistryUser::Nobody => None,
    };
    let rows: Vec<_> =
        state.store().registry_accesses().await?.into_iter().filter(|a| a.environment_id == env.id).collect();
    Ok(all
        .into_iter()
        .filter(|r| match rows.iter().find(|a| a.registry_id == r.id) {
            None => true,
            Some(a) => viewer.is_some_and(|v| a.allows(v.user.id, &v.principal.teams)),
        })
        .collect())
}

/// Credentials of the usable registries.
pub async fn auths_for(
    state: &AppState,
    env: &Environment,
    who: RegistryUser<'_>,
) -> ApiResult<Vec<crane_docker::registry::RegistryAuth>> {
    let mut out = Vec::new();
    for r in usable(state, env, who).await? {
        out.extend(state.registry_auth(&r).await.map_err(ApiError::internal)?);
    }
    Ok(out)
}

/// For `POST /images/create`: the `X-Registry-Auth` to send. An upstream-style
/// `{"registryId": N}` reference is resolved to registry N's credentials (if usable);
/// with no header, credentials are picked by the image's registry host among the usable
/// registries. Other headers pass unchanged.
pub async fn pull_auth(
    state: &AppState,
    env: &Environment,
    who: RegistryUser<'_>,
    image: &str,
    header: Option<&str>,
) -> ApiResult<Option<String>> {
    use crane_docker::registry::{find_for_image, registry_id_reference, x_registry_auth};
    match header.map(|h| (h, registry_id_reference(h))) {
        Some((_, Some(0))) => Ok(None),
        Some((_, Some(id))) => {
            let r = usable(state, env, who)
                .await?
                .into_iter()
                .find(|r| r.id == id)
                .ok_or_else(|| ApiError::forbidden("This registry is not available to you on this environment"))?;
            Ok(state.registry_auth(&r).await.map_err(ApiError::internal)?.map(|a| x_registry_auth(&a)))
        }
        Some((h, None)) => Ok(Some(h.to_owned())),
        None => {
            let auths = auths_for(state, env, who).await?;
            Ok(find_for_image(&auths, image).map(x_registry_auth))
        }
    }
}

#[derive(Debug, Default, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
struct AccessUpdate {
    #[serde(default)]
    useraccesspolicies: std::collections::BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    teamaccesspolicies: std::collections::BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    namespaces: Vec<String>,
    /// container-crane: lift the restriction (usable by everyone with registry use).
    #[serde(default)]
    unrestricted: bool,
}

/// `GET /api/endpoints/{id}/registries`: registries the caller may use there.
pub async fn for_environment(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> ApiResult<Json<Vec<Registry>>> {
    let env = state.store().environment(id).await?;
    if !super::environments::access(&state, &auth, &env).await?.has_any() {
        return Err(ApiError::forbidden("No access to this environment"));
    }
    let access = accesses_view(&state, &auth).await?;
    Ok(Json(
        usable(&state, &env, RegistryUser::User(&auth)).await?.iter().map(|r| with_access(dto(r), &access)).collect(),
    ))
}

/// `PUT /api/endpoints/{id}/registries/{registryId}` (admin): who may use the registry
/// on that environment (empty policies: administrators only, as the reference does);
/// `{"Unrestricted": true}` makes it usable by everyone allowed to use registries.
pub async fn set_access(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, registry)): Path<(i64, i64)>,
    body: Bytes,
) -> ApiResult<StatusCode> {
    auth.require_admin()?;
    state.store().environment(id).await?;
    state.store().registry(registry).await?;
    let p: AccessUpdate = parse_body(&body)?;
    if p.unrestricted {
        state.store().clear_registry_access(registry, id).await?;
        return Ok(StatusCode::NO_CONTENT);
    }
    let ids = |m: &std::collections::BTreeMap<String, serde_json::Value>| -> ApiResult<Vec<i64>> {
        m.keys().map(|k| k.parse().map_err(|_| ApiError::bad_request(format!("Invalid id {k}")))).collect()
    };
    let a = crane_store::RegistryAccess {
        registry_id: registry,
        environment_id: id,
        users: ids(&p.useraccesspolicies)?,
        teams: ids(&p.teamaccesspolicies)?,
        namespaces: p.namespaces,
    };
    for u in &a.users {
        state.store().user(*u).await.map_err(|_| ApiError::bad_request(format!("Unknown user {u}")))?;
    }
    for t in &a.teams {
        state.store().team(*t).await.map_err(|_| ApiError::bad_request(format!("Unknown team {t}")))?;
    }
    state.store().set_registry_access(&a).await?;
    Ok(StatusCode::NO_CONTENT)
}

type AccessView = Vec<crane_store::RegistryAccess>;

/// Access rows, shown to administrators only.
async fn accesses_view(state: &AppState, auth: &Auth) -> ApiResult<AccessView> {
    Ok(if auth.principal.is_admin() { state.store().registry_accesses().await? } else { vec![] })
}

fn with_access(mut r: Registry, rows: &AccessView) -> Registry {
    let policy = |ids: &[i64]| -> serde_json::Map<String, serde_json::Value> {
        ids.iter().map(|i| (i.to_string(), serde_json::json!({"RoleId": 0}))).collect()
    };
    r.registry_accesses = rows
        .iter()
        .filter(|a| a.registry_id == r.id)
        .map(|a| {
            (
                a.environment_id.to_string(),
                serde_json::json!({"UserAccessPolicies": policy(&a.users), "TeamAccessPolicies": policy(&a.teams),
                    "Namespaces": a.namespaces}),
            )
        })
        .collect();
    r
}
