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

    // LDAP was the source's sign-in method: imported and active (reader password kept,
    // never shown). Administrators keep signing in locally; other users go to the
    // directory, unreachable here.
    assert_eq!(report["ldap"], true);
    let (s, jwt) =
        call(&app, "POST", "/api/auth", None, Some(json!({"Username": "admin", "Password": "fixture-password-1"})))
            .await;
    assert_eq!(s, StatusCode::OK, "{jwt}");
    let admin0 = jwt["jwt"].as_str().unwrap().to_owned();
    let (_, settings) = call(&app, "GET", "/api/settings", Some(&admin0), None).await;
    assert_eq!(settings["AuthenticationMethod"], 2, "{settings}");
    let ldap = &settings["LDAPSettings"];
    assert_eq!(ldap["URLs"], json!(["ldap://ldap.internal:389"]), "{ldap}");
    assert_eq!((ldap["StartTLS"].as_bool(), ldap["AutoCreateUsers"].as_bool()), (Some(true), Some(true)));
    assert_eq!(ldap["SearchSettings"][0]["UserNameAttribute"], "uid");
    assert!(ldap["TLSConfig"]["TLSCACert"].as_str().unwrap().contains("BEGIN CERTIFICATE"), "{ldap}");
    assert!(!settings.to_string().contains("fixture-ldap-pass"));
    let (s, _) =
        call(&app, "POST", "/api/auth", None, Some(json!({"Username": "alice", "Password": "fixture-password-1"})))
            .await;
    assert_ne!(s, StatusCode::OK, "alice authenticates against the (unreachable) directory");
    let (s, _) = call(&app, "PUT", "/api/settings", Some(&admin0), Some(json!({"AuthenticationMethod": 1}))).await;
    assert_eq!(s, StatusCode::OK);

    // Back on internal sign-in, the imported bcrypt hash still logs in.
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
    assert_eq!(report["resource_controls"].as_i64(), Some(2));
    // Alice owns stack "web" through its imported control.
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
    // Granted to alice on environment 1; administrators-only elsewhere, as in the source.
    let acc = &regs[0]["RegistryAccesses"];
    assert_eq!(acc["1"]["UserAccessPolicies"], json!({"2": {"RoleId": 0}}), "{acc}");
    assert_eq!(acc["3"]["UserAccessPolicies"], json!({}), "{acc}");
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

/// `--import-from-url`: a second instance imports a running one through the
/// compatible API (here another container-crane), with an administrator API key.
#[tokio::test(flavor = "multi_thread")]
async fn imports_through_the_api_of_a_running_instance() {
    let src_dir = tempfile::tempdir().unwrap();
    let pw = src_dir.path().join("pw");
    std::fs::write(&pw, "admin-password-123").unwrap();
    let cfg = Config::parse_from([
        "container-crane",
        "--data",
        src_dir.path().join("data").to_str().unwrap(),
        "--admin-password-file",
        pw.to_str().unwrap(),
        "--docker-bin",
        "/bin/true",
    ]);
    let state = AppState::from_parts(
        cfg,
        crane_store::Store::in_memory().await.unwrap(),
        crane_store::crypto::SecretBox::new(&[3u8; 32]).unwrap(),
    )
    .await
    .unwrap();
    let source = crane_server::api::router(state);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    let app = source.clone();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });

    let (_, v) =
        call(&source, "POST", "/api/auth", None, Some(json!({"Username": "admin", "Password": "admin-password-123"})))
            .await;
    let admin = v["jwt"].as_str().unwrap().to_owned();
    let a = Some(admin.as_str());
    let (_, dev) = call(
        &source,
        "POST",
        "/api/users",
        a,
        Some(json!({"Username": "dev", "Password": "dev-password-123", "Role": 2})),
    )
    .await;
    let (_, team) = call(&source, "POST", "/api/teams", a, Some(json!({"Name": "ops"}))).await;
    let (st, _) = call(
        &source,
        "POST",
        "/api/team_memberships",
        a,
        Some(json!({"UserID": dev["Id"], "TeamID": team["Id"], "Role": 2})),
    )
    .await;
    assert!(st.is_success());
    let (_, env) = call(
        &source,
        "POST",
        "/api/crane/environments",
        a,
        Some(json!({"name": "local", "kind": "docker", "url": "unix:///var/run/none.sock"})),
    )
    .await;
    let env_id = env["id"].as_i64().unwrap();
    call(&source, "POST", "/api/crane/role-bindings", a, Some(json!({"subject": {"kind": "user", "id": dev["Id"]}, "scope": {"kind": "environment", "id": env_id}, "role": "standard_user"}))).await;
    let (st, r) = call(&source, "POST", "/api/registries", a, Some(json!({"Name": "priv", "Type": 3, "URL": "registry.example:5000", "Authentication": true, "Username": "u", "Password": "p"}))).await;
    assert!(st.is_success(), "{r}");
    let (st, s) = call(&source, "POST", &format!("/api/stacks/create/standalone/string?endpointId={env_id}"), a, Some(json!({"Name": "web", "StackFileContent": "services:\n  web:\n    image: nginx\n", "Env": [{"name": "A", "value": "1"}]}))).await;
    assert!(st.is_success(), "{s}");
    let (st, rc) = call(
        &source,
        "POST",
        "/api/resource_controls",
        a,
        Some(json!({"ResourceID": format!("{env_id}_web"), "Type": 6, "Teams": [team["Id"]]})),
    )
    .await;
    assert!(st.is_success(), "{rc}");
    let (_, key) = call(
        &source,
        "POST",
        "/api/users/1/tokens",
        a,
        Some(json!({"description": "migrate", "password": "admin-password-123"})),
    )
    .await;

    // A non-admin key is refused; then the real import.
    let dst = tempfile::tempdir().unwrap();
    let key_file = dst.path().join("key");
    let new_pw = dst.path().join("pw");
    std::fs::write(&new_pw, "new-admin-password-456\n").unwrap();
    let open = |key: &str, data: &str| {
        std::fs::write(&key_file, key).unwrap();
        AppState::open(Config::parse_from([
            "container-crane",
            "--data",
            dst.path().join(data).to_str().unwrap(),
            "--import-from-url",
            &base,
            "--import-api-key-file",
            key_file.to_str().unwrap(),
            "--admin-password-file",
            new_pw.to_str().unwrap(),
        ]))
    };
    let (_, jwt) =
        call(&source, "POST", "/api/auth", None, Some(json!({"Username": "dev", "Password": "dev-password-123"})))
            .await;
    let (_, dev_key) = call(
        &source,
        "POST",
        &format!("/api/users/{}/tokens", dev["Id"]),
        jwt["jwt"].as_str(),
        Some(json!({"description": "x", "password": "dev-password-123"})),
    )
    .await;
    let (_, eps) = call(&source, "GET", "/api/endpoints", a, None).await;
    assert_eq!(eps[0]["UserAccessPolicies"][dev["Id"].to_string()]["RoleId"], 3, "{eps}");
    let (_, eps) = call(&source, "GET", "/api/endpoints", jwt["jwt"].as_str(), None).await;
    assert_eq!(eps[0]["UserAccessPolicies"], json!({}), "policies are for administrators only");
    let Err(err) = open(dev_key["rawAPIKey"].as_str().unwrap(), "refused").await else {
        panic!("non-admin key accepted")
    };
    assert!(format!("{err:#}").contains("administrator"), "{err:#}");

    let state = open(key["rawAPIKey"].as_str().unwrap(), "data").await.unwrap();
    let app = crane_server::api::router(state.clone());
    let (st, v) =
        call(&app, "POST", "/api/auth", None, Some(json!({"Username": "admin", "Password": "new-admin-password-456"})))
            .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let t = v["jwt"].as_str().unwrap().to_owned();
    let (st, _) =
        call(&app, "POST", "/api/auth", None, Some(json!({"Username": "dev", "Password": "dev-password-123"}))).await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "passwords cannot come through the API");
    let (_, users) = call(&app, "GET", "/api/users", Some(&t), None).await;
    assert_eq!(users.as_array().unwrap().len(), 2);
    let (_, m) = call(&app, "GET", "/api/team_memberships", Some(&t), None).await;
    assert_eq!(m.as_array().unwrap().len(), 1);
    let (_, regs) = call(&app, "GET", "/api/registries", Some(&t), None).await;
    assert_eq!(regs[0]["Username"], "u");
    let (_, stacks) = call(&app, "GET", "/api/stacks", Some(&t), None).await;
    let sid = stacks[0]["Id"].as_i64().unwrap();
    assert_eq!(stacks[0]["Env"][0]["value"], "1");
    assert_eq!(stacks[0]["ResourceControl"]["TeamAccesses"][0]["TeamId"], team["Id"], "ownership comes along");
    let (_, f) = call(&app, "GET", &format!("/api/stacks/{sid}/file"), Some(&t), None).await;
    assert!(f["StackFileContent"].as_str().unwrap().contains("nginx"), "{f}");
    let (_, b) = call(&app, "GET", "/api/crane/role-bindings", Some(&t), None).await;
    assert_eq!(b.as_array().unwrap().len(), 1, "{b}");

    let report: Value =
        serde_json::from_slice(&std::fs::read(dst.path().join("data/import-report.json")).unwrap()).unwrap();
    assert_eq!(report["source"], base.as_str());
    let warnings = report["warnings"].to_string();
    assert!(warnings.contains("through the API") && warnings.contains("registry 1"), "{warnings}");
    drop(app);
    drop(state);
    // Second start: already imported, the source is not contacted again.
    std::fs::write(&key_file, "invalid").unwrap();
    assert!(open("invalid", "data").await.is_ok());
}
