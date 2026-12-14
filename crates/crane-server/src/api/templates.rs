//! App templates (`/api/templates`) and custom templates (`/api/custom_templates`).
//!
//! App templates come from the document at the configured URL (`--templates` or the
//! `TemplatesURL` setting; none by default), cached for a few minutes. Custom templates
//! are stored under `<data>/custom_templates/{id}`; their visibility follows resource
//! controls of type 8: an administrator's templates are public, other users' private to
//! their author until shared.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Multipart, Path, RawQuery, State};
use axum::http::StatusCode;
use crane_compat::templates::{CustomTemplate, CustomTemplateInput, FileContent};
use crane_core::ownership::{ResourceControl, kind};
use crane_store::{CustomTemplateRecord, GitConfig};
use serde_json::{Value, json};

use super::auth::Auth;
use super::error::{ApiError, ApiResult, parse_body};
use super::stacks::git::{config_json, fetch_into, git_err};
use crate::git as g;
use crate::state::AppState;

const CACHE_TTL: Duration = Duration::from_secs(300);
const MAX_DOCUMENT: usize = 10 << 20;
const MAX_FILE: usize = 4 << 20;
const ENTRY: &str = "docker-compose.yml";
const REPO: &str = "repo";

// --- App templates ---------------------------------------------------------------------

async fn document(state: &AppState) -> ApiResult<Arc<Value>> {
    let url = state.templates_url().await;
    if url.is_empty() {
        return Ok(Arc::new(json!({"version": "3", "templates": []})));
    }
    let mut cache = state.templates_cache().lock().await;
    if let Some((at, u, doc)) = cache.as_ref()
        && *u == url
        && at.elapsed() < CACHE_TTL
    {
        return Ok(doc.clone());
    }
    let unreachable = |e: String| ApiError::new(StatusCode::BAD_GATEWAY, "Unable to retrieve the app templates", e);
    let res = state.http().get(&url).send().await.map_err(|e| unreachable(e.to_string()))?;
    if !res.status().is_success() {
        return Err(unreachable(res.status().to_string()));
    }
    if res.content_length().is_some_and(|l| l as usize > MAX_DOCUMENT) {
        return Err(unreachable("document too large".into()));
    }
    let bytes = res.bytes().await.map_err(|e| unreachable(e.to_string()))?;
    if bytes.len() > MAX_DOCUMENT {
        return Err(unreachable("document too large".into()));
    }
    let mut doc: Value = serde_json::from_slice(&bytes).map_err(|e| unreachable(format!("invalid JSON: {e}")))?;
    let Some(list) = doc.get_mut("templates").and_then(Value::as_array_mut) else {
        return Err(unreachable("no \"templates\" array".into()));
    };
    // Templates are addressed by their position (1-based) when the document has no ids.
    for (i, t) in list.iter_mut().enumerate() {
        if let Some(o) = t.as_object_mut()
            && !o.get("id").is_some_and(Value::is_i64)
        {
            o.insert("id".into(), json!(i + 1));
        }
    }
    let doc = Arc::new(doc);
    *cache = Some((Instant::now(), url, doc.clone()));
    Ok(doc)
}

fn admin_only(t: &Value) -> bool {
    t.get("administrator_only").and_then(Value::as_bool).unwrap_or(false)
}

/// `GET /api/templates`.
pub async fn app_templates(State(state): State<AppState>, auth: Auth) -> ApiResult<Json<Value>> {
    let doc = document(&state).await?;
    let admin = auth.principal.is_admin();
    let templates: Vec<&Value> =
        doc["templates"].as_array().map(|a| a.iter().filter(|t| admin || !admin_only(t)).collect()).unwrap_or_default();
    Ok(Json(json!({"version": doc.get("version").cloned().unwrap_or(json!("3")), "templates": templates})))
}

/// `POST /api/templates/{id}/file`: the stack file of a Git-based app template.
pub async fn app_template_file(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> ApiResult<Json<FileContent>> {
    let doc = document(&state).await?;
    let t = doc["templates"]
        .as_array()
        .and_then(|a| a.iter().find(|t| t["id"].as_i64() == Some(id)))
        .filter(|t| auth.principal.is_admin() || !admin_only(t))
        .ok_or_else(|| ApiError::not_found("No such template"))?;
    let repo = &t["repository"];
    let (Some(url), Some(path)) = (repo["url"].as_str(), repo["stackfile"].as_str()) else {
        return Err(ApiError::bad_request("This template has no repository"));
    };
    g::validate_url(url).map_err(git_err)?;
    g::validate_path(path).map_err(git_err)?;
    let cfg = GitConfig { url: url.into(), config_file_path: path.into(), ..Default::default() };
    let tmp =
        tempfile::Builder::new().prefix(".template-").tempdir_in(&state.config().data).map_err(ApiError::internal)?;
    fetch_into(&state, tmp.path(), &cfg).await?;
    let content = tokio::fs::read_to_string(tmp.path().join(REPO).join(path))
        .await
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    Ok(Json(FileContent { file_content: content }))
}

// --- Custom templates ------------------------------------------------------------------

fn dir(state: &AppState, id: i64) -> PathBuf {
    state.config().data.join("custom_templates").join(id.to_string())
}

fn file_path(state: &AppState, t: &CustomTemplateRecord) -> PathBuf {
    let d = dir(state, t.id);
    if t.git.is_some() { d.join(REPO).join(&t.entry_point) } else { d.join(&t.entry_point) }
}

async fn control(state: &AppState, id: i64) -> ApiResult<Option<ResourceControl>> {
    Ok(state.store().resource_control_for(kind::CUSTOM_TEMPLATE, &id.to_string()).await?)
}

async fn visible(state: &AppState, auth: &Auth, t: &CustomTemplateRecord) -> ApiResult<bool> {
    if auth.principal.is_admin() || t.created_by_user_id == auth.user.id {
        return Ok(true);
    }
    Ok(control(state, t.id).await?.is_some_and(|rc| rc.allows(&auth.principal)))
}

async fn load(state: &AppState, auth: &Auth, id: i64, edit: bool) -> ApiResult<CustomTemplateRecord> {
    let t = state.store().custom_template(id).await?;
    if !visible(state, auth, &t).await? {
        return Err(ApiError::not_found("No such custom template"));
    }
    if edit && !auth.principal.is_admin() && t.created_by_user_id != auth.user.id {
        return Err(ApiError::forbidden("Only the author or an administrator can change this template"));
    }
    Ok(t)
}

async fn dto(state: &AppState, t: &CustomTemplateRecord) -> ApiResult<CustomTemplate> {
    let rc = control(state, t.id).await?;
    Ok(CustomTemplate {
        id: t.id,
        title: t.title.clone(),
        description: t.description.clone(),
        project_path: dir(state, t.id).display().to_string(),
        entry_point: t.entry_point.clone(),
        created_by_user_id: t.created_by_user_id,
        note: t.note.clone(),
        platform: t.platform,
        logo: t.logo.clone(),
        kind: t.template_type,
        resource_control: rc.map(|rc| json!(crane_compat::ownership::ResourceControl::from(&rc))),
        variables: t.variables.clone(),
        git_config: t.git.as_ref().map(config_json),
        is_compose_format: t.is_compose_format,
        edge_template: false,
    })
}

/// Checks the common fields and fills a record (without id, entry point, git).
fn record(auth: &Auth, p: &CustomTemplateInput) -> ApiResult<CustomTemplateRecord> {
    let title = p.title.trim();
    if title.is_empty() || title.len() > 200 {
        return Err(ApiError::bad_request("Title is required (at most 200 characters)"));
    }
    if p.description.trim().is_empty() {
        return Err(ApiError::bad_request("Description is required"));
    }
    if !(1..=3).contains(&p.kind) {
        return Err(ApiError::bad_request("Type must be 1 (Swarm), 2 (compose) or 3 (Kubernetes)"));
    }
    let platform = p.platform.unwrap_or(1);
    if platform != 1 && platform != 2 {
        return Err(ApiError::bad_request("Platform must be 1 (Linux) or 2 (Windows)"));
    }
    let logo = p.logo.trim();
    if !(logo.is_empty() || logo.starts_with("https://") || logo.starts_with("http://")) || logo.len() > 2048 {
        return Err(ApiError::bad_request("Logo must be an http(s) URL"));
    }
    if p.edgetemplate {
        return Err(ApiError::bad_request("Edge templates are not supported"));
    }
    let variables = p.variables.clone().filter(|v| !v.is_null()).unwrap_or_else(|| json!([]));
    if !variables.is_array() {
        return Err(ApiError::bad_request("Variables must be an array"));
    }
    Ok(CustomTemplateRecord {
        id: 0,
        title: title.to_owned(),
        description: p.description.trim().to_owned(),
        note: p.note.clone(),
        logo: logo.to_owned(),
        platform,
        template_type: p.kind,
        entry_point: ENTRY.into(),
        created_by_user_id: auth.user.id,
        variables,
        is_compose_format: p.iscomposeformat,
        git: None,
    })
}

fn check_content(content: &str) -> ApiResult<()> {
    if content.trim().is_empty() {
        return Err(ApiError::bad_request("FileContent is required"));
    }
    if content.len() > MAX_FILE {
        return Err(ApiError::bad_request("The template file is too large"));
    }
    Ok(())
}

/// Stores a new template with its file; administrators' templates are public.
async fn create(
    state: &AppState,
    auth: &Auth,
    rec: CustomTemplateRecord,
    content: &str,
) -> ApiResult<Json<CustomTemplate>> {
    check_content(content)?;
    let t = state.store().create_custom_template(&rec).await?;
    let d = dir(state, t.id);
    let written = async {
        tokio::fs::create_dir_all(&d).await?;
        tokio::fs::write(d.join(&t.entry_point), content).await
    }
    .await;
    if let Err(e) = written {
        let _ = state.store().delete_custom_template(t.id).await;
        return Err(ApiError::internal(e));
    }
    claim(state, auth, t.id).await;
    Ok(Json(dto(state, &t).await?))
}

async fn claim(state: &AppState, auth: &Auth, id: i64) {
    let admin = auth.principal.is_admin();
    let rc = ResourceControl {
        resource_type: kind::CUSTOM_TEMPLATE,
        resource_id: id.to_string(),
        public: admin,
        users: if admin { vec![] } else { vec![auth.user.id] },
        ..Default::default()
    };
    if let Err(e) = state.store().create_resource_control(&rc).await {
        tracing::warn!(template = id, error = %e, "recording template ownership failed");
    }
}

/// `GET /api/custom_templates?type=&edge=`.
pub async fn list(
    State(state): State<AppState>,
    auth: Auth,
    RawQuery(q): RawQuery,
) -> ApiResult<Json<Vec<CustomTemplate>>> {
    let mut types = Vec::new();
    let mut edge = false;
    for (k, v) in url::form_urlencoded::parse(q.unwrap_or_default().as_bytes()) {
        match k.as_ref() {
            "type" | "type[]" => types.extend(v.parse::<i64>().ok()),
            "edge" => edge = v == "true",
            _ => {}
        }
    }
    let mut out = Vec::new();
    if edge {
        return Ok(Json(out));
    }
    for t in state.store().custom_templates().await? {
        if (types.is_empty() || types.contains(&t.template_type)) && visible(&state, &auth, &t).await? {
            out.push(dto(&state, &t).await?);
        }
    }
    Ok(Json(out))
}

/// `POST /api/custom_templates/create/string`.
pub async fn create_string(State(state): State<AppState>, auth: Auth, body: Bytes) -> ApiResult<Json<CustomTemplate>> {
    let p: CustomTemplateInput = parse_body(&body)?;
    let rec = record(&auth, &p)?;
    create(&state, &auth, rec, &p.filecontent).await
}

/// `POST /api/custom_templates/create/file`: multipart with the fields of the string
/// method (`Variables` as JSON) and the template in part `file`.
pub async fn create_file(
    State(state): State<AppState>,
    auth: Auth,
    mut form: Multipart,
) -> ApiResult<Json<CustomTemplate>> {
    let mut fields = serde_json::Map::new();
    let mut content = String::new();
    while let Some(field) = form.next_field().await.map_err(|e| ApiError::bad_request(e.body_text()))? {
        let name = field.name().unwrap_or_default().to_ascii_lowercase();
        let value = field.text().await.map_err(|e| ApiError::bad_request(e.body_text()))?;
        match name.as_str() {
            "file" => content = value,
            "platform" | "type" => {
                let n: i64 =
                    value.trim().parse().map_err(|_| ApiError::bad_request(format!("{name} must be a number")))?;
                fields.insert(name, json!(n));
            }
            "variables" if !value.trim().is_empty() => {
                let v: Value = serde_json::from_str(&value)
                    .map_err(|_| ApiError::bad_request("Variables must be a JSON array"))?;
                fields.insert(name, v);
            }
            "title" | "description" | "note" | "logo" => {
                fields.insert(name, json!(value));
            }
            _ => {}
        }
    }
    let p: CustomTemplateInput = serde_json::from_value(Value::Object(fields)).map_err(ApiError::internal)?;
    let rec = record(&auth, &p)?;
    create(&state, &auth, rec, &content).await
}

async fn git_config(state: &AppState, p: &CustomTemplateInput, old: Option<&GitConfig>) -> ApiResult<GitConfig> {
    let url = p.repositoryurl.trim();
    let path = p.composefilepathinrepository.trim();
    g::validate_url(url).map_err(git_err)?;
    g::validate_path(path).map_err(git_err)?;
    let password_secret = if !p.repositoryauthentication {
        None
    } else if !p.repositorypassword.is_empty() {
        let ct = state.secrets().encrypt(p.repositorypassword.as_bytes()).map_err(ApiError::internal)?;
        Some(state.store().put_secret("git_password", &ct).await?)
    } else if let Some(sid) = old.and_then(|o| o.password_secret) {
        Some(sid) // unchanged password
    } else {
        return Err(ApiError::bad_request("RepositoryPassword is required with authentication"));
    };
    Ok(GitConfig {
        url: url.to_owned(),
        reference: p.repositoryreferencename.trim().to_owned(),
        config_file_path: path.to_owned(),
        username: if p.repositoryauthentication { p.repositoryusername.clone() } else { String::new() },
        password_secret,
        skip_tls_verify: p.tlsskipverify,
        ..Default::default()
    })
}

async fn drop_secret(state: &AppState, cfg: &GitConfig, keep: Option<i64>) {
    if let Some(sid) = cfg.password_secret
        && Some(sid) != keep
    {
        let _ = state.store().delete_secret(sid).await;
    }
}

/// `POST /api/custom_templates/create/repository`.
pub async fn create_repository(
    State(state): State<AppState>,
    auth: Auth,
    body: Bytes,
) -> ApiResult<Json<CustomTemplate>> {
    let p: CustomTemplateInput = parse_body(&body)?;
    let mut rec = record(&auth, &p)?;
    let mut cfg = git_config(&state, &p, None).await?;
    rec.entry_point = cfg.config_file_path.clone();
    let t = match state.store().create_custom_template(&rec).await {
        Ok(t) => t,
        Err(e) => {
            drop_secret(&state, &cfg, None).await;
            return Err(e.into());
        }
    };
    let fetched = fetch_into(&state, &dir(&state, t.id), &cfg).await;
    let mut t = match fetched {
        Ok(commit) => {
            cfg.commit = commit;
            let mut t = t;
            t.git = Some(cfg);
            state.store().update_custom_template(&t).await?
        }
        Err(e) => {
            let _ = tokio::fs::remove_dir_all(dir(&state, t.id)).await;
            let _ = state.store().delete_custom_template(t.id).await;
            drop_secret(&state, &cfg, None).await;
            return Err(e);
        }
    };
    claim(&state, &auth, t.id).await;
    t = state.store().custom_template(t.id).await?;
    Ok(Json(dto(&state, &t).await?))
}

/// `GET /api/custom_templates/{id}`.
pub async fn get(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<Json<CustomTemplate>> {
    let t = load(&state, &auth, id, false).await?;
    Ok(Json(dto(&state, &t).await?))
}

/// `GET /api/custom_templates/{id}/file`.
pub async fn file(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<Json<FileContent>> {
    let t = load(&state, &auth, id, false).await?;
    let content = tokio::fs::read_to_string(file_path(&state, &t))
        .await
        .map_err(|_| ApiError::not_found("Template file not found"))?;
    Ok(Json(FileContent { file_content: content }))
}

/// `PUT /api/custom_templates/{id}`: the author or an administrator. Git templates take
/// repository fields (and are fetched again); the others take `FileContent`.
pub async fn update(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<Json<CustomTemplate>> {
    let old = load(&state, &auth, id, true).await?;
    let p: CustomTemplateInput = parse_body(&body)?;
    let mut rec = record(&auth, &p)?;
    rec.id = id;
    rec.created_by_user_id = old.created_by_user_id;
    if let Some(old_git) = &old.git {
        let mut cfg = git_config(&state, &p, Some(old_git)).await?;
        let keep = old_git.password_secret;
        match fetch_into(&state, &dir(&state, id), &cfg).await {
            Ok(commit) => cfg.commit = commit,
            Err(e) => {
                drop_secret(&state, &cfg, keep).await;
                return Err(e);
            }
        }
        if cfg.password_secret != keep {
            drop_secret(&state, old_git, None).await;
        }
        rec.entry_point = cfg.config_file_path.clone();
        rec.git = Some(cfg);
    } else {
        check_content(&p.filecontent)?;
        rec.entry_point = old.entry_point.clone();
        tokio::fs::write(dir(&state, id).join(&rec.entry_point), &p.filecontent).await.map_err(ApiError::internal)?;
    }
    let t = state.store().update_custom_template(&rec).await?;
    Ok(Json(dto(&state, &t).await?))
}

/// `PUT /api/custom_templates/{id}/git_fetch`: fetches the repository again.
pub async fn git_fetch(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<Json<FileContent>> {
    let mut t = load(&state, &auth, id, true).await?;
    let Some(mut cfg) = t.git.clone() else {
        return Err(ApiError::bad_request("This template is not stored in a Git repository"));
    };
    cfg.commit = fetch_into(&state, &dir(&state, id), &cfg).await?;
    t.git = Some(cfg);
    let t = state.store().update_custom_template(&t).await?;
    let content = tokio::fs::read_to_string(file_path(&state, &t)).await.map_err(ApiError::internal)?;
    Ok(Json(FileContent { file_content: content }))
}

/// `DELETE /api/custom_templates/{id}`.
pub async fn delete(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    let t = load(&state, &auth, id, true).await?;
    state.store().delete_custom_template(id).await?;
    let _ = tokio::fs::remove_dir_all(dir(&state, id)).await;
    let _ = state.store().delete_resource_control_for(kind::CUSTOM_TEMPLATE, &id.to_string()).await;
    if let Some(g) = &t.git {
        drop_secret(&state, g, None).await;
    }
    Ok(StatusCode::NO_CONTENT)
}
