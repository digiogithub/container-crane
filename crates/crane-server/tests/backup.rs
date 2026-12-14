//! Backup on one instance, restore on a fresh one with a different instance key.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use clap::Parser;
use crane_server::config::Config;
use crane_server::state::AppState;
use serde_json::{Value, json};
use tower::ServiceExt;

fn config(data: &std::path::Path, setup_token: bool) -> Config {
    let mut args = vec!["container-crane".to_owned(), "--data".into(), data.display().to_string()];
    if !setup_token {
        args.push("--no-setup-token".into());
    }
    Config::parse_from(args)
}

async fn send(app: &axum::Router, req: Request<Body>) -> (StatusCode, Vec<u8>) {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    (status, axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap().to_vec())
}

async fn json_call(
    app: &axum::Router,
    method: &str,
    path: &str,
    auth: Option<&str>,
    body: Value,
) -> (StatusCode, Value) {
    let mut b = Request::builder().method(method).uri(path).header("content-type", "application/json");
    if let Some(a) = auth {
        b = b.header("Authorization", format!("Bearer {a}"));
    }
    let (s, bytes) = send(app, b.body(Body::from(body.to_string())).unwrap()).await;
    (s, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

fn restore_req(file: &[u8], password: &str, token: Option<&str>) -> Request<Body> {
    let mut body = Vec::new();
    body.extend_from_slice(
        b"--XB\r\nContent-Disposition: form-data; name=\"file\"; filename=\"b\"\r\nContent-Type: application/octet-stream\r\n\r\n",
    );
    body.extend_from_slice(file);
    body.extend_from_slice(
        format!("\r\n--XB\r\nContent-Disposition: form-data; name=\"password\"\r\n\r\n{password}\r\n--XB--\r\n")
            .as_bytes(),
    );
    let mut b = Request::post("/api/restore").header("content-type", "multipart/form-data; boundary=XB");
    if let Some(t) = token {
        b = b.header("X-Setup-Token", t);
    }
    b.body(Body::from(body)).unwrap()
}

#[tokio::test]
async fn backup_restores_on_a_fresh_instance_with_another_key() {
    let tmp = tempfile::tempdir().unwrap();
    let (a_dir, b_dir) = (tmp.path().join("a"), tmp.path().join("b"));

    // Source instance: an administrator, a registry password (a secret), a stack file.
    let a = AppState::open(config(&a_dir, false)).await.unwrap();
    let app = crane_server::api::router(a.clone());
    let creds = json!({"Username": "root", "Password": "a-very-long-password"});
    assert!(json_call(&app, "POST", "/api/users/admin/init", None, creds.clone()).await.0.is_success());
    let (_, jwt) = json_call(&app, "POST", "/api/auth", None, creds.clone()).await;
    let admin = jwt["jwt"].as_str().unwrap().to_owned();
    let (s, r) = json_call(&app, "POST", "/api/registries", Some(&admin), json!({"Name": "priv", "Type": 3, "URL": "reg.example:5000", "Authentication": true, "Username": "u", "Password": "registry-secret"})).await;
    assert!(s.is_success(), "{r}");
    std::fs::create_dir_all(a_dir.join("compose/7")).unwrap();
    std::fs::write(a_dir.join("compose/7/docker-compose.yml"), "services: {}\n").unwrap();

    let req = |auth: Option<&str>, body: Value| {
        let mut b = Request::post("/api/backup").header("content-type", "application/json");
        if let Some(a) = auth {
            b = b.header("Authorization", format!("Bearer {a}"));
        }
        b.body(Body::from(body.to_string())).unwrap()
    };
    assert_eq!(send(&app, req(None, json!({}))).await.0, StatusCode::UNAUTHORIZED);
    let (s, plain) = send(&app, req(Some(&admin), json!({}))).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(&plain[..2], b"\x1f\x8b", "gzip");
    let (s, sealed) = send(&app, req(Some(&admin), json!({"password": "backup-pw"}))).await;
    assert_eq!(s, StatusCode::OK);
    assert!(sealed.starts_with(b"CRANEBK1"));

    // Fresh instance with its own key and a setup token.
    let b = AppState::open(config(&b_dir, true)).await.unwrap();
    let token = b.setup_token().unwrap().to_owned();
    let app_b = crane_server::api::router(b.clone());
    assert_eq!(send(&app_b, restore_req(&sealed, "backup-pw", None)).await.0, StatusCode::FORBIDDEN);
    assert_eq!(send(&app_b, restore_req(&sealed, "wrong", Some(&token))).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(send(&app_b, restore_req(&sealed, "", Some(&token))).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(send(&app_b, restore_req(b"not a backup", "", Some(&token))).await.0, StatusCode::BAD_REQUEST);
    let (s, body) = send(&app_b, restore_req(&sealed, "backup-pw", Some(&token))).await;
    assert_eq!(s, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    tokio::time::timeout(std::time::Duration::from_secs(1), b.restart_requested()).await.unwrap();
    b.store().close().await;
    drop((app_b, b));

    // The next start applies it: same users, secrets readable with B's key, files back.
    let b = AppState::open(config(&b_dir, true)).await.unwrap();
    assert!(b.setup_token().is_none(), "an administrator exists again");
    let app_b = crane_server::api::router(b.clone());
    assert_eq!(json_call(&app_b, "POST", "/api/auth", None, creds).await.0, StatusCode::OK);
    let auths = b.registry_auths().await.unwrap();
    assert_eq!(auths[0].password, "registry-secret");
    assert!(b_dir.join("compose/7/docker-compose.yml").is_file());
    assert!(
        std::fs::read_dir(&b_dir).unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".pre-restore-"))
    );
    assert!(!b_dir.join(".restore").exists());
    assert_ne!(std::fs::read(a_dir.join("secret.key")).unwrap(), std::fs::read(b_dir.join("secret.key")).unwrap());

    // Restoring needs a fresh instance.
    assert_eq!(send(&app_b, restore_req(&plain, "", None)).await.0, StatusCode::CONFLICT);
}
