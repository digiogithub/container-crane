//! System and status endpoints.

use axum::Json;
use axum::extract::State;
use axum::http::{StatusCode, Uri};
use axum::response::IntoResponse;
use crane_compat::system::{BuildInfo, Status, SystemVersion};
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
