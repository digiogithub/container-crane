//! First start with --import-portainer against the generated reference-shaped store.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use clap::Parser;
use crane_server::config::Config;
use crane_server::state::AppState;
use serde_json::{Value, json};
use tower::ServiceExt;

fn copy_dir(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &to.join(e.file_name()));
        } else {
            std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
        }
    }
}

async fn call(
    app: &axum::Router,
    method: &str,
    path: &str,
    auth: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut b = Request::builder().method(method).uri(path).header("content-type", "application/json");
    if let Some(a) = auth {
        b = b.header("Authorization", format!("Bearer {a}"));
    }
    let res = app
        .clone()
        .oneshot(b.body(body.map(|v| Body::from(v.to_string())).unwrap_or_else(Body::empty)).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

fn config(data: &std::path::Path, source: &std::path::Path, key: Option<&std::path::Path>) -> Config {
    let mut args = vec![
        "container-crane".to_owned(),
        "--data".into(),
        data.display().to_string(),
        "--import-portainer".into(),
        source.display().to_string(),
        "--no-setup-token".into(),
    ];
    if let Some(k) = key {
        args.extend(["--import-key-file".into(), k.display().to_string()]);
    }
    Config::parse_from(args)
}

#[tokio::test]
async fn imports_an_encrypted_store_and_keeps_ids_passwords_and_access() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("source");
    copy_dir(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../crane-migrate/tests/fixtures/portainer"),
        &source,
    );
    std::fs::remove_file(source.join("portainer.db")).unwrap(); // only the .edb remains
    let data = tmp.path().join("data");

    // Without the key file the start is refused.
    assert!(AppState::open(config(&data, &source, None)).await.is_err());

    let state = AppState::open(config(&data, &source, Some(&source.join("secret.key")))).await.unwrap();
    assert_eq!(state.instance_id(), "11111111-2222-3333-4444-555555555555");
    let report: Value = serde_json::from_slice(&std::fs::read(data.join("import-report.json")).unwrap()).unwrap();
    assert_eq!(
        (report["users"].as_i64(), report["environments"].as_i64(), report["stacks"].as_i64()),
        (Some(3), Some(4), Some(2))
    );
    // The agent key is kept, so agents that pinned the old server still trust us.
    let key = std::fs::read_to_string(source.join("portainer.key")).unwrap();
    assert_eq!(state.agent_public_key(), crane_docker::agent::AgentSigner::from_pem(&key).unwrap().public_key_hex());
    let app = crane_server::api::router(state);

    // Imported bcrypt hash still logs in.
    let (s, jwt) =
        call(&app, "POST", "/api/auth", None, Some(json!({"Username": "alice", "Password": "fixture-password-1"})))
            .await;
    assert_eq!(s, StatusCode::OK, "{jwt}");
    let alice = jwt["jwt"].as_str().unwrap().to_owned();
    // Direct policy on environment 1, team policy (group 2) on environment 3.
    let (_, envs) = call(&app, "GET", "/api/endpoints", Some(&alice), None).await;
    let mut ids: Vec<i64> = envs.as_array().unwrap().iter().map(|e| e["Id"].as_i64().unwrap()).collect();
    ids.sort();
    assert_eq!(ids, [1, 3]);
    let (_, file) = call(&app, "GET", "/api/stacks/1/file", Some(&alice), None).await;
    assert!(file["StackFileContent"].as_str().unwrap().contains("alpine:${TAG}"), "{file}");
    let (_, stack) = call(&app, "GET", "/api/stacks/1", Some(&alice), None).await;
    assert_eq!((stack["CreatedBy"].as_str(), stack["CreationDate"].as_i64()), (Some("admin"), Some(1700000200)));

    let (s, jwt) =
        call(&app, "POST", "/api/auth", None, Some(json!({"Username": "admin", "Password": "fixture-password-1"})))
            .await;
    assert_eq!(s, StatusCode::OK);
    let admin = jwt["jwt"].as_str().unwrap().to_owned();
    let (_, teams) = call(&app, "GET", "/api/teams", Some(&admin), None).await;
    assert_eq!(teams[0]["Name"], "ops");
    let (_, list) = call(&app, "GET", "/api/crane/environments", Some(&admin), None).await;
    let remote = list.as_array().unwrap().iter().find(|e| e["id"] == 3).unwrap();
    assert_eq!(remote["tls_enabled"], true);
    let (_, regs) = call(&app, "GET", "/api/registries", Some(&admin), None).await;
    assert_eq!(
        (regs[0]["URL"].as_str(), regs[0]["Authentication"].as_bool()),
        (Some("registry.internal:5000"), Some(true))
    );
    let (_, keys) = call(&app, "GET", "/api/users/2/tokens", Some(&admin), None).await;
    assert_eq!(keys[0]["prefix"], "ptr_abc");
    drop(app);

    // A second start with the same flag is a no-op.
    let again = AppState::open(config(&data, &source, Some(&source.join("secret.key")))).await;
    assert!(again.is_ok());
}

#[tokio::test]
async fn refuses_to_import_into_a_used_database() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let pw = tmp.path().join("pw");
    std::fs::write(&pw, "admin-password-123").unwrap();
    AppState::open(Config::parse_from([
        "container-crane",
        "--data",
        data.to_str().unwrap(),
        "--admin-password-file",
        pw.to_str().unwrap(),
    ]))
    .await
    .unwrap();
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../crane-migrate/tests/fixtures/portainer");
    let err = AppState::open(config(&data, &source, None)).await.unwrap_err();
    assert!(format!("{err:#}").contains("already has users"), "{err:#}");
}
