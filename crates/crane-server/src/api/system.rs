//! System and status endpoints.

use axum::Json;
use axum::extract::State;
use axum::http::{StatusCode, Uri};
use axum::response::IntoResponse;
use crane_compat::system::{BuildInfo, PublicSettings, Status, SystemInfo, SystemVersion};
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

/// `GET /api/settings/public` (public). Our SSO buttons come from
/// `/api/crane/auth/providers`; this reports internal authentication.
pub async fn public_settings(State(state): State<AppState>) -> Json<PublicSettings> {
    Json(PublicSettings {
        authentication_method: 1,
        oauth_login_uri: String::new(),
        oauth_logout_uri: String::new(),
        oauth_hide_internal_auth: false,
        required_password_length: state.config().password_min_length as i64,
        enable_telemetry: false,
        logo_url: String::new(),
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
