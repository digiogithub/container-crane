//! `/api/ssl`: certificate upload and the plain HTTP switch.

use axum::body::Body;
use axum::http::{Method, Request};
use clap::Parser;
use crane_server::config::Config;
use crane_server::state::AppState;
use serde_json::{Value, json};
use tower::ServiceExt;

async fn call(router: &axum::Router, m: Method, path: &str, auth: &str, body: Option<Value>) -> (u16, Value) {
    let mut req = Request::builder().method(m).uri(path).header("Content-Type", "application/json");
    if !auth.is_empty() {
        req = req.header("Authorization", auth);
    }
    let res = router
        .clone()
        .oneshot(req.body(Body::from(body.map(|b| b.to_string()).unwrap_or_default())).unwrap())
        .await
        .unwrap();
    let st = res.status().as_u16();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20).await.unwrap();
    (st, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

#[tokio::test]
async fn ssl_settings_store_an_uploaded_certificate() {
    let dir = tempfile::tempdir().unwrap();
    let pw = dir.path().join("pw");
    std::fs::write(&pw, "admin-password-123").unwrap();
    let data = dir.path().join("data");
    let config = Config::parse_from([
        "container-crane",
        "--data",
        data.to_str().unwrap(),
        "--admin-password-file",
        pw.to_str().unwrap(),
    ]);
    let store = crane_store::Store::in_memory().await.unwrap();
    let state =
        AppState::from_parts(config, store, crane_store::crypto::SecretBox::new(&[3u8; 32]).unwrap()).await.unwrap();
    let router = crane_server::api::router(state);
    let (_, jwt) = call(
        &router,
        Method::POST,
        "/api/auth",
        "",
        Some(json!({"username": "admin", "password": "admin-password-123"})),
    )
    .await;
    let admin = format!("Bearer {}", jwt["jwt"].as_str().unwrap());

    let (st, v) = call(&router, Method::GET, "/api/ssl", &admin, None).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!((v["selfSigned"].as_bool(), v["httpEnabled"].as_bool()), (Some(true), Some(true)));

    let a = rcgen::generate_simple_self_signed(vec!["crane.test".to_owned()]).unwrap();
    let b = rcgen::generate_simple_self_signed(vec!["other.test".to_owned()]).unwrap();
    let mismatched = json!({"cert": a.cert.pem(), "key": b.signing_key.serialize_pem()});
    assert_eq!(call(&router, Method::PUT, "/api/ssl", &admin, Some(mismatched)).await.0, 400);
    assert_eq!(call(&router, Method::PUT, "/api/ssl", &admin, Some(json!({"cert": "x"}))).await.0, 400);
    let good = json!({"Cert": a.cert.pem(), "Key": a.signing_key.serialize_pem(), "HTTPEnabled": false});
    let (st, v) = call(&router, Method::PUT, "/api/ssl", &admin, Some(good)).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!((v["selfSigned"].as_bool(), v["httpEnabled"].as_bool()), (Some(false), Some(false)));
    assert_eq!(std::fs::read_to_string(data.join("certs/cert.pem")).unwrap(), a.cert.pem());
    let m = crane_server::tls::load_or_create(&data, None, None).unwrap();
    assert!(!m.self_signed, "the uploaded certificate is used on the next start");
    assert_eq!(call(&router, Method::GET, "/api/ssl", "", None).await.0, 401);
}
