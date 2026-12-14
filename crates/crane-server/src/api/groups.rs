//! Compatible environment groups, tags and `PUT /api/endpoints/{id}` (admin only).

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use crane_compat::endpoints::Endpoint;
use crane_compat::groups::{
    AccessPolicies, EndpointGroup, EndpointUpdatePayload, GroupCreatePayload, GroupUpdatePayload, Tag, TagCreatePayload,
};
use crane_core::model::EnvironmentKind;
use crane_store::{EnvironmentUpdate, GroupRecord, StoreError, TagRecord};

use super::auth::Auth;
use super::error::{ApiError, ApiResult, parse_body};
use crate::state::AppState;

fn tag(t: TagRecord) -> Tag {
    Tag {
        id: t.id,
        name: t.name,
        endpoints: t.environment_ids.iter().map(|i| (i.to_string(), true)).collect(),
        endpoint_groups: t.group_ids.iter().map(|i| (i.to_string(), true)).collect(),
    }
}

fn group(g: GroupRecord) -> EndpointGroup {
    EndpointGroup {
        id: g.id,
        name: g.name,
        description: g.description,
        tag_ids: g.tag_ids,
        user_access_policies: Default::default(),
        team_access_policies: Default::default(),
    }
}

fn with_policies(
    mut g: EndpointGroup,
    policies: &impl Fn(
        crane_core::rbac::Scope,
    ) -> (serde_json::Map<String, serde_json::Value>, serde_json::Map<String, serde_json::Value>),
) -> EndpointGroup {
    let (u, t) = policies(crane_core::rbac::Scope::EnvironmentGroup(g.id));
    g.user_access_policies = u.into_iter().collect();
    g.team_access_policies = t.into_iter().collect();
    g
}

/// Replaces the bindings on `scope` with compatible access policies (`RoleId` 0, the
/// only value the reference CE edition uses, means Standard user).
async fn apply_policies(
    state: &AppState,
    scope: crane_core::rbac::Scope,
    users: Option<AccessPolicies>,
    teams: Option<AccessPolicies>,
) -> ApiResult<()> {
    for (is_team, policies) in [(false, users), (true, teams)] {
        let Some(policies) = policies else { continue };
        let mut bindings = Vec::new();
        for (id, v) in policies {
            let id: i64 =
                id.parse().map_err(|_| ApiError::bad_request(format!("Invalid id {id} in access policies")))?;
            let role_id = v.get("roleid").and_then(serde_json::Value::as_i64).unwrap_or(0);
            let role = if role_id == 0 {
                crane_core::rbac::BuiltinRole::StandardUser
            } else {
                crane_core::rbac::BuiltinRole::from_id(role_id)
                    .ok_or_else(|| ApiError::bad_request(format!("Unknown RoleId {role_id}")))?
            };
            if is_team {
                state.store().team(id).await.map_err(|_| ApiError::bad_request(format!("Unknown team {id}")))?;
            } else {
                state.store().user(id).await.map_err(|_| ApiError::bad_request(format!("Unknown user {id}")))?;
            }
            bindings.push((id, role));
        }
        state.store().replace_scope_bindings(scope, is_team, &bindings).await?;
    }
    Ok(())
}

fn name(n: &str) -> ApiResult<&str> {
    let n = n.trim();
    if n.is_empty() || n.len() > 128 { Err(ApiError::bad_request("Invalid name")) } else { Ok(n) }
}

/// `GET /api/tags` (any authenticated user, as in the reference).
pub async fn list_tags(State(state): State<AppState>, _auth: Auth) -> ApiResult<Json<Vec<Tag>>> {
    Ok(Json(state.store().tags().await?.into_iter().map(tag).collect()))
}

/// `POST /api/tags` (admin).
pub async fn create_tag(State(state): State<AppState>, auth: Auth, body: Bytes) -> ApiResult<Json<Tag>> {
    auth.require_admin()?;
    let p: TagCreatePayload = parse_body(&body)?;
    let id = state.store().create_tag(name(&p.name)?).await?;
    let t = state.store().tags().await?.into_iter().find(|t| t.id == id).ok_or(StoreError::NotFound)?;
    Ok(Json(tag(t)))
}

/// `DELETE /api/tags/{id}` (admin).
pub async fn delete_tag(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    auth.require_admin()?;
    state.store().delete_tag(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/endpoint_groups` (admin).
pub async fn list_groups(State(state): State<AppState>, auth: Auth) -> ApiResult<Json<Vec<EndpointGroup>>> {
    auth.require_admin()?;
    let policies = super::environments::access_policies(&state, &auth).await?;
    Ok(Json(state.store().groups().await?.into_iter().map(|g| with_policies(group(g), &policies)).collect()))
}

/// `GET /api/endpoint_groups/{id}` (admin).
pub async fn get_group(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> ApiResult<Json<EndpointGroup>> {
    auth.require_admin()?;
    let policies = super::environments::access_policies(&state, &auth).await?;
    Ok(Json(with_policies(group(state.store().group(id).await?), &policies)))
}

/// `POST /api/endpoint_groups` (admin).
pub async fn create_group(State(state): State<AppState>, auth: Auth, body: Bytes) -> ApiResult<Json<EndpointGroup>> {
    auth.require_admin()?;
    let p: GroupCreatePayload = parse_body(&body)?;
    for e in &p.associatedendpoints {
        state.store().environment(*e).await?;
    }
    let g = state.store().create_group(name(&p.name)?, &p.description, &p.tagids, &p.associatedendpoints).await?;
    Ok(Json(group(g)))
}

/// `PUT /api/endpoint_groups/{id}` (admin).
pub async fn update_group(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<Json<EndpointGroup>> {
    auth.require_admin()?;
    let p: GroupUpdatePayload = parse_body(&body)?;
    let n = match &p.name {
        Some(n) => Some(name(n)?),
        None => None,
    };
    state.store().group(id).await?;
    apply_policies(&state, crane_core::rbac::Scope::EnvironmentGroup(id), p.useraccesspolicies, p.teamaccesspolicies)
        .await?;
    let g = state.store().update_group(id, n, p.description.as_deref(), p.tagids.as_deref()).await?;
    Ok(Json(group(g)))
}

/// `DELETE /api/endpoint_groups/{id}` (admin).
pub async fn delete_group(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    auth.require_admin()?;
    if id == crane_core::model::UNASSIGNED_GROUP_ID {
        return Err(ApiError::bad_request("The Unassigned group cannot be deleted"));
    }
    state.store().delete_group(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /api/endpoint_groups/{id}/endpoints/{endpointId}` (admin): move into the group.
pub async fn add_to_group(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, env)): Path<(i64, i64)>,
) -> ApiResult<StatusCode> {
    auth.require_admin()?;
    state.store().group(id).await?;
    state.store().update_environment(env, EnvironmentUpdate { group_id: Some(id), ..Default::default() }).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /api/endpoint_groups/{id}/endpoints/{endpointId}` (admin): back to Unassigned.
pub async fn remove_from_group(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, env)): Path<(i64, i64)>,
) -> ApiResult<StatusCode> {
    auth.require_admin()?;
    if state.store().environment(env).await?.group_id != id {
        return Err(ApiError::bad_request("The environment is not in this group"));
    }
    state
        .store()
        .update_environment(
            env,
            EnvironmentUpdate { group_id: Some(crane_core::model::UNASSIGNED_GROUP_ID), ..Default::default() },
        )
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Body of `PUT /api/endpoints/relations`: `{"Relations": {"<id>": {"Group", "Tags",
/// "EdgeGroups"}}}` (keys are lowercased by `parse_body`).
#[derive(Debug, serde::Deserialize)]
struct RelationsPayload {
    relations: std::collections::BTreeMap<i64, Relation>,
}

#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
struct Relation {
    group: Option<i64>,
    tags: Option<Vec<i64>>,
    edgegroups: Option<Vec<i64>>,
}

/// `PUT /api/endpoints/relations` (admin): sets the group and/or the tags of several
/// environments. Everything is checked before anything changes: an unknown
/// environment, group or tag is a 404 and nothing is applied. Edge groups do not exist
/// here: a non-empty `EdgeGroups` is a 400.
pub async fn update_relations(State(state): State<AppState>, auth: Auth, body: Bytes) -> ApiResult<StatusCode> {
    auth.require_admin()?;
    let p: RelationsPayload = parse_body(&body)?;
    let tags: std::collections::BTreeSet<i64> = state.store().tags().await?.iter().map(|t| t.id).collect();
    for (id, r) in &p.relations {
        state.store().environment(*id).await?;
        if let Some(g) = r.group {
            state.store().group(g).await?;
        }
        if let Some(t) = r.tags.iter().flatten().find(|t| !tags.contains(t)) {
            return Err(ApiError::not_found(format!("Unknown tag {t}")));
        }
        if r.edgegroups.as_ref().is_some_and(|g| !g.is_empty()) {
            return Err(ApiError::bad_request("Edge groups are not supported"));
        }
    }
    for (id, r) in p.relations {
        let mut tags = r.tags;
        if let Some(t) = tags.as_mut() {
            t.sort_unstable();
            t.dedup();
        }
        state
            .store()
            .update_environment(id, EnvironmentUpdate { group_id: r.group, tag_ids: tags, ..Default::default() })
            .await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /api/endpoints/{id}` (admin).
pub async fn update_endpoint(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<Json<Endpoint>> {
    auth.require_admin()?;
    let p: EndpointUpdatePayload = parse_body(&body)?;
    let current = state.store().environment(id).await?;
    if let Some(url) = &p.url {
        match current.kind {
            EnvironmentKind::Docker => {
                crane_docker::engine::EngineAddr::parse(url).map_err(|e| ApiError::bad_request(e.to_string()))?;
            }
            _ => return Err(ApiError::bad_request("The URL of this environment type cannot be changed")),
        }
    }
    if let Some(g) = p.groupid {
        state.store().group(g).await?;
    }
    if let Some(tls) = p.tls {
        set_tls(&state, &current, tls, p.tlsskipverify.unwrap_or(false), p.tlsskipclientverify.unwrap_or(false))
            .await?;
    }
    apply_policies(&state, crane_core::rbac::Scope::Environment(id), p.useraccesspolicies, p.teamaccesspolicies)
        .await?;
    let n = match &p.name {
        Some(n) => Some(name(n)?.to_owned()),
        None => None,
    };
    let env = state
        .store()
        .update_environment(
            id,
            EnvironmentUpdate {
                name: n,
                url: p.url,
                public_url: p.publicurl.map(|u| Some(u).filter(|u| !u.is_empty())),
                group_id: p.groupid,
                tag_ids: p.tagids,
            },
        )
        .await?;
    state.forget_engine(id);
    Ok(Json(super::environments::endpoint_dto(&state, env).await?))
}

/// Directory of TLS files uploaded for environment `id` (`/api/upload/tls`).
pub(crate) fn tls_upload_dir(state: &AppState, id: i64) -> std::path::PathBuf {
    state.config().data.join("tls").join(id.to_string())
}

/// Turns TLS on (from the uploaded files, or keeping the stored ones) or off.
async fn set_tls(
    state: &AppState,
    env: &crane_core::model::Environment,
    on: bool,
    skip_verify: bool,
    skip_client_verify: bool,
) -> ApiResult<()> {
    if env.kind != EnvironmentKind::Docker {
        return Err(ApiError::bad_request("TLS settings apply to Docker API environments"));
    }
    let mut config = state.store().environment_config(env.id).await?;
    let old = config.get("tls_secret").and_then(serde_json::Value::as_i64);
    if !on {
        if let Some(obj) = config.as_object_mut() {
            obj.remove("tls_secret");
        }
        state.store().set_environment_config(env.id, &config).await?;
        if let Some(sid) = old {
            let _ = state.store().delete_secret(sid).await;
        }
        return Ok(());
    }
    let mut m = match old {
        Some(sid) => {
            let plain = state.secrets().decrypt(&state.store().secret(sid).await?).map_err(ApiError::internal)?;
            serde_json::from_slice(&plain).map_err(ApiError::internal)?
        }
        None => crane_docker::engine::TlsMaterial::default(),
    };
    let dir = tls_upload_dir(state, env.id);
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).ok();
    if let Some(ca) = read("ca.pem") {
        m.ca_pem = Some(ca);
    }
    if let Some(c) = read("cert.pem") {
        m.cert_pem = Some(c);
    }
    if let Some(k) = read("key.pem") {
        m.key_pem = Some(k);
    }
    if skip_client_verify {
        (m.cert_pem, m.key_pem) = (None, None);
    }
    m.skip_verify = skip_verify;
    let crane_docker::engine::EngineAddr::Tcp { host, .. } =
        crane_docker::engine::EngineAddr::parse(&env.url).map_err(|e| ApiError::bad_request(e.to_string()))?
    else {
        return Err(ApiError::bad_request("TLS applies to tcp:// engines only"));
    };
    crane_docker::engine::EngineTls::new(&m, &host).map_err(|e| ApiError::bad_request(e.to_string()))?;
    let ct =
        state.secrets().encrypt(&serde_json::to_vec(&m).map_err(ApiError::internal)?).map_err(ApiError::internal)?;
    let sid = state.store().put_secret("docker_tls", &ct).await?;
    if let Some(obj) = config.as_object_mut() {
        obj.insert("tls_secret".into(), sid.into());
    } else {
        config = serde_json::json!({ "tls_secret": sid });
    }
    state.store().set_environment_config(env.id, &config).await?;
    if let Some(sid) = old {
        let _ = state.store().delete_secret(sid).await;
    }
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

#[derive(Debug, serde::Deserialize)]
pub struct UploadQuery {
    #[serde(default)]
    folder: String,
}

/// `POST /api/upload/tls/{ca|cert|key}?folder=<environment id>` (admin): multipart `file`;
/// applied by the next `PUT /api/endpoints/{id}` with `TLS: true`.
pub async fn upload_tls(
    State(state): State<AppState>,
    auth: Auth,
    Path(kind): Path<String>,
    axum::extract::Query(q): axum::extract::Query<UploadQuery>,
    mut form: axum::extract::Multipart,
) -> ApiResult<StatusCode> {
    auth.require_admin()?;
    if !matches!(kind.as_str(), "ca" | "cert" | "key") {
        return Err(ApiError::bad_request("certificate must be ca, cert or key"));
    }
    let id: i64 = q.folder.parse().map_err(|_| ApiError::bad_request("folder must be an environment id"))?;
    state.store().environment(id).await?;
    let mut content = None;
    while let Some(field) = form.next_field().await.map_err(|e| ApiError::bad_request(e.body_text()))? {
        if field.name().is_some_and(|n| n.eq_ignore_ascii_case("file")) {
            content = Some(field.text().await.map_err(|e| ApiError::bad_request(e.body_text()))?);
        }
    }
    let content = content
        .filter(|c| c.contains("-----BEGIN"))
        .ok_or_else(|| ApiError::bad_request("A PEM file (part \"file\") is required"))?;
    let dir = tls_upload_dir(&state, id);
    std::fs::create_dir_all(&dir).map_err(ApiError::internal)?;
    write_private(&dir.join(format!("{kind}.pem")), content.as_bytes()).map_err(ApiError::internal)?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(unix)]
fn write_private(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let _ = std::fs::remove_file(path);
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
    f.write_all(data)
}

#[cfg(not(unix))]
fn write_private(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    std::fs::write(path, data)
}
