//! Router-level tests (no network).

use axum::body::Body;
use axum::http::{Request, StatusCode};
use clap::Parser;
use crane_server::config::Config;
use crane_server::state::AppState;
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;

async fn app() -> axum::Router {
    let config = Config::parse_from(["container-crane", "--compat-version", "2.45.0"]);
    let store = crane_store::Store::in_memory().await.unwrap();
    let secrets = crane_store::crypto::SecretBox::new(&[0u8; 32]).unwrap();
    crane_server::api::router(AppState::new(config, store, secrets, "test-instance".into()))
}

async fn get_json(path: &str) -> (StatusCode, Value) {
    let res = app().await.oneshot(Request::get(path).body(Body::empty()).unwrap()).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

#[tokio::test]
async fn status_is_compatible() {
    let (code, body) = get_json("/api/status").await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(body["Version"], "2.45.0");
    assert_eq!(body["InstanceID"], "test-instance");
}

#[tokio::test]
async fn system_version_reports_compat_version() {
    let (code, body) = get_json("/api/system/version").await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(body["ServerVersion"], "2.45.0");
}

#[tokio::test]
async fn unknown_api_route_is_json_404() {
    let (code, body) = get_json("/api/nope").await;
    assert_eq!(code, StatusCode::NOT_FOUND);
    assert!(body["details"].as_str().unwrap().contains("/api/nope"));
}

#[tokio::test]
async fn native_info_has_instance_id() {
    let (code, body) = get_json("/api/crane/system/info").await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(body["instance_id"], "test-instance");
}
