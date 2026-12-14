//! System and status endpoints.

use axum::Json;
use axum::extract::State;
use axum::http::{StatusCode, Uri};
use axum::response::IntoResponse;
use crane_compat::system::{
    BuildInfo, InternalAuthSettings, PublicSettings, Settings, SettingsUpdate, Status, SystemInfo, SystemVersion,
    format_go_duration, parse_go_duration,
};
use crane_core::model::EnvironmentKind;

use super::auth::Auth;
use super::error::ApiResult;
use serde_json::json;

use crate::state::AppState;

/// `GET /api/status` and `GET /api/system/status` (public).
pub async fn status(State(state): State<AppState>) -> Json<Status> {
    Json(Status { version: state.config().compat_version.clone(), instance_id: state.instance_id().to_owned() })
}

/// `GET /api/system/version`.
pub async fn version(State(state): State<AppState>) -> Json<SystemVersion> {
    let v = state.config().compat_version.clone();
    Json(SystemVersion {
        latest_version: String::new(),
        update_available: false,
        server_version: v.clone(),
        database_version: v,
        server_edition: "CE".into(),
        build: BuildInfo { git_commit: env!("CARGO_PKG_VERSION").into(), ..BuildInfo::default() },
    })
}

/// Where this server runs.
fn platform() -> &'static str {
    if std::env::var_os("KUBERNETES_SERVICE_HOST").is_some() {
        "Kubernetes"
    } else if std::path::Path::new("/.dockerenv").exists() {
        "Docker Standalone"
    } else {
        "Unknown"
    }
}

/// `GET /api/system/info` (authenticated).
pub async fn compat_info(State(state): State<AppState>, _auth: Auth) -> ApiResult<Json<SystemInfo>> {
    let envs = state.store().environments().await?;
    let count = |f: fn(EnvironmentKind) -> bool| envs.iter().filter(|e| f(e.kind)).count() as i64;
    Ok(Json(SystemInfo {
        platform: platform().into(),
        agents: count(|k| matches!(k, EnvironmentKind::DockerAgent | EnvironmentKind::KubernetesAgent)),
        edge_agents: count(|k| matches!(k, EnvironmentKind::DockerEdgeAgent | EnvironmentKind::KubernetesEdgeAgent)),
    }))
}

/// `GET /api/system/nodes` (authenticated): nodes across every environment, from their
/// last snapshots (an environment never snapshotted counts as one node).
pub async fn nodes(State(state): State<AppState>, _auth: Auth) -> ApiResult<Json<serde_json::Value>> {
    let envs = state.store().environments().await?;
    let snaps = state.store().snapshots().await?;
    let nodes: u64 = envs
        .iter()
        .map(|e| {
            snaps.iter().find(|s| s.environment_id == e.id).and_then(|s| s.data["NodeCount"].as_u64()).unwrap_or(1)
        })
        .sum();
    Ok(Json(serde_json::json!({"nodes": nodes})))
}

/// `GET /api/motd` (authenticated). The reference fetches its message of the day from
/// its vendor; this server contacts no one, so the message is always empty.
pub async fn motd(_auth: Auth) -> Json<serde_json::Value> {
    // `Hash` is a Go byte slice, which encodes as a base64 string (the spec says array).
    Json(serde_json::json!({"Title": "", "Message": "", "ContentLayout": {}, "Style": "", "Hash": ""}))
}

/// `GET /api/settings/public` (public). Our SSO buttons come from
/// `/api/crane/auth/providers`; this reports internal authentication.
/// `GET /api/settings` (administrators).
pub async fn settings(
    State(state): State<AppState>,
    auth: super::auth::Auth,
) -> super::error::ApiResult<Json<Settings>> {
    auth.require_admin()?;
    Ok(Json(settings_dto(&state).await))
}

async fn settings_dto(state: &AppState) -> Settings {
    let rt = state.runtime_settings().await;
    Settings {
        authentication_method: rt.authentication_method.unwrap_or(super::ldap::METHOD_INTERNAL),
        ldap_settings: super::ldap::load(state).await.to_compat(),
        logo_url: rt.logo_url.unwrap_or_default(),
        snapshot_interval: format_go_duration(state.snapshot_interval().await),
        user_session_timeout: format_go_duration(state.session_secs().await),
        kubeconfig_expiry: "0".into(),
        enable_telemetry: false,
        templates_url: state.templates_url().await,
        helm_repository_url: state.helm_repository().await,
        enable_edge_compute_features: false,
        mcp_enabled: rt.mcp_enabled.unwrap_or(true),
        mcp_write_tools: rt.mcp_write_tools.unwrap_or(true),
        black_listed_labels: vec![],
        internal_auth_settings: InternalAuthSettings {
            required_password_length: state.config().password_min_length as i64,
        },
    }
}

/// `PUT /api/settings` (administrators): `LogoURL`, `SnapshotInterval` (≥ 1m, or
/// `0s` to disable), `UserSessionTimeout` (1m..30 days, applies to new sessions);
/// `EnableTelemetry` is accepted and stays off; `AuthenticationMethod` (1 internal,
/// 2 LDAP) and `LDAPSettings` (ADR 0006). Other fields are ignored.
pub async fn update_settings(
    State(state): State<AppState>,
    auth: super::auth::Auth,
    body: axum::body::Bytes,
) -> super::error::ApiResult<Json<Settings>> {
    use super::error::{ApiError, parse_body};
    auth.require_admin()?;
    let p: SettingsUpdate = parse_body(&body)?;
    let mut rt = state.runtime_settings().await;
    // LDAP: merge and validate first, write only once everything else is valid too.
    let method = match p.authenticationmethod {
        None => rt.authentication_method.unwrap_or(super::ldap::METHOD_INTERNAL),
        Some(m @ (super::ldap::METHOD_INTERNAL | super::ldap::METHOD_LDAP)) => m,
        Some(_) => {
            return Err(ApiError::bad_request(
                "AuthenticationMethod must be 1 (internal) or 2 (LDAP); OAuth sign-in is configured on the server",
            ));
        }
    };
    let ldap_update = match p.ldapsettings {
        Some(u) => {
            let m = super::ldap::merge(&super::ldap::load(&state).await, u)?;
            super::ldap::validate(&m)?;
            Some(m)
        }
        None => None,
    };
    if method == super::ldap::METHOD_LDAP {
        let m = match &ldap_update {
            Some(m) => m.clone(),
            None => super::ldap::Merged { settings: super::ldap::load(&state).await, new_password: None },
        };
        super::ldap::validate(&m)?;
        super::ldap::check_complete(&m)?;
    }
    rt.authentication_method = Some(method);
    if let Some(url) = p.logourl {
        let url = url.trim().to_owned();
        if !(url.is_empty() || url.starts_with("https://") || url.starts_with("http://")) || url.len() > 2048 {
            return Err(ApiError::bad_request("LogoURL must be an http(s) URL"));
        }
        rt.logo_url = (!url.is_empty()).then_some(url);
    }
    if let Some(s) = p.snapshotinterval {
        let secs = parse_go_duration(&s).ok_or_else(|| ApiError::bad_request("Invalid SnapshotInterval"))?;
        if secs != 0 && secs < 60 {
            return Err(ApiError::bad_request("SnapshotInterval must be at least 1m (or 0s to disable)"));
        }
        rt.snapshot_interval_secs = Some(secs);
    }
    if let Some(s) = p.usersessiontimeout {
        let secs = parse_go_duration(&s).ok_or_else(|| ApiError::bad_request("Invalid UserSessionTimeout"))?;
        if !(60..=30 * 86400).contains(&secs) {
            return Err(ApiError::bad_request("UserSessionTimeout must be between 1m and 720h"));
        }
        rt.session_secs = Some(secs);
    }
    if let Some(url) = p.templatesurl {
        let url = url.trim().to_owned();
        if !(url.is_empty() || url.starts_with("https://") || url.starts_with("http://")) || url.len() > 2048 {
            return Err(ApiError::bad_request("TemplatesURL must be an http(s) URL"));
        }
        rt.templates_url = Some(url);
    }
    if let Some(url) = p.helmrepositoryurl {
        let url = url.trim().trim_end_matches('/').to_owned();
        if !(url.is_empty() || url.starts_with("https://") || url.starts_with("http://")) || url.len() > 2048 {
            return Err(ApiError::bad_request("HelmRepositoryURL must be an http(s) URL"));
        }
        rt.helm_repository_url = Some(url);
    }
    if let Some(b) = p.mcpenabled {
        rt.mcp_enabled = Some(b);
    }
    if let Some(b) = p.mcpwritetools {
        rt.mcp_write_tools = Some(b);
    }
    if let Some(m) = ldap_update {
        super::ldap::save(&state, m).await?;
    }
    state.set_runtime_settings(&rt).await.map_err(ApiError::internal)?;
    Ok(Json(settings_dto(&state).await))
}

pub async fn public_settings(State(state): State<AppState>) -> Json<PublicSettings> {
    let rt = state.runtime_settings().await;
    Json(PublicSettings {
        authentication_method: rt.authentication_method.unwrap_or(super::ldap::METHOD_INTERNAL),
        oauth_login_uri: String::new(),
        oauth_logout_uri: String::new(),
        oauth_hide_internal_auth: false,
        required_password_length: state.config().password_min_length as i64,
        enable_telemetry: false,
        logo_url: rt.logo_url.unwrap_or_default(),
        enable_edge_compute_features: false,
        show_kompose_build_option: false,
        is_docker_desktop_extension: false,
    })
}

/// `GET /api/crane/system/info` (native API).
pub async fn info(State(state): State<AppState>) -> impl IntoResponse {
    Json(json!({
        "name": "container-crane",
        "version": env!("CARGO_PKG_VERSION"),
        "compat_version": state.config().compat_version,
        "instance_id": state.instance_id(),
        "uptime_secs": state.uptime_secs(),
    }))
}

/// Fallback: JSON 404 under `/api/`, otherwise the embedded web UI (SPA routing:
/// unknown paths serve `index.html`).
pub async fn not_found(uri: Uri) -> axum::response::Response {
    let path = uri.path();
    if path.starts_with("/api/") || path == "/api" {
        tracing::debug!(path, "route not implemented");
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "message": "Not found", "details": format!("{path} is not implemented") })),
        )
            .into_response();
    }
    crate::ui::serve(path)
}
