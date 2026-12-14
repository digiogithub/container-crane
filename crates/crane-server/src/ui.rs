//! The embedded web UI (built SPA from `web/build`).
//!
//! Release builds embed the files; debug builds read them from disk so `pnpm build`
//! output is picked up without recompiling. When the UI has not been built, a short
//! placeholder page explains how to build it.

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
// Relative to the crate root (rust-embed resolves it from CARGO_MANIFEST_DIR).
#[folder = "../../web/build"]
#[allow_missing = true]
struct Assets;

const PLACEHOLDER: &str = "<!doctype html><title>container-crane</title><h1>container-crane</h1>\
<p>The web UI is not built. Run <code>pnpm --dir web build</code> and restart, or use the API.</p>";

/// Serves `path` from the embedded UI with SPA fallback.
pub fn serve(path: &str) -> Response {
    let rel = path.trim_start_matches('/');
    let rel = if rel.is_empty() { "index.html" } else { rel };
    if let Some(r) = file(rel) {
        return r;
    }
    // Asset-looking paths (with an extension) are real misses; routes fall back to the app.
    let last = rel.rsplit('/').next().unwrap_or("");
    if last.contains('.') && !last.ends_with(".html") {
        return StatusCode::NOT_FOUND.into_response();
    }
    file("index.html").unwrap_or_else(|| Html(PLACEHOLDER).into_response())
}

fn file(rel: &str) -> Option<Response> {
    let f = Assets::get(rel)?;
    let mime = f.metadata.mimetype().to_owned();
    let mut res = f.data.into_owned().into_response();
    let h = res.headers_mut();
    if let Ok(v) = HeaderValue::from_str(&mime) {
        h.insert(header::CONTENT_TYPE, v);
    }
    // Hashed build assets are immutable; HTML and the service worker must revalidate.
    let cache = if rel.starts_with("_app/immutable/") { "public, max-age=31536000, immutable" } else { "no-cache" };
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    Some(res)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_assets_are_404_and_routes_fall_back() {
        assert_eq!(serve("/_app/immutable/definitely-missing.js").status(), StatusCode::NOT_FOUND);
        let r = serve("/docker/containers");
        assert_eq!(r.status(), StatusCode::OK);
    }

    #[test]
    fn built_ui_is_embedded() {
        let built = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/build/index.html");
        if built.exists() {
            assert!(Assets::get("index.html").is_some(), "web/build exists but was not embedded");
        }
    }
}
