//! HTTP routes.
//!
//! - `/api/*`: the Portainer-compatible API (DTOs from `crane-compat`), ADR 0008.
//! - `/api/crane/*`: the native API.
//! - `/healthz`: liveness probe.

mod system;

use axum::Router;
use axum::routing::get;
use tower_http::trace::TraceLayer;

use crate::state::AppState;

/// Builds the complete router.
pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/api/status", get(system::status))
        .route("/api/system/status", get(system::status))
        .route("/api/system/version", get(system::version))
        .route("/api/crane/system/info", get(system::info))
        .fallback(system::not_found)
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}
