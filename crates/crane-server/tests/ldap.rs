//! LDAP authentication (ADR 0006): settings, `POST /api/ldap/check` and `POST /api/auth`.
//!
//! The tests without `#[ignore]` need no directory. `real_directory` runs against a
//! throwaway OpenLDAP whose URL is in `CRANE_TEST_LDAP`:
//!
//! ```sh
//! docker run -d --name crane-ldap --label crane.test=1 -p 127.0.0.1:13890:389 \
//!   -e LDAP_ADMIN_PASSWORD=admin -e LDAP_READONLY_USER=true \
//!   -e LDAP_READONLY_USER_USERNAME=reader -e LDAP_READONLY_USER_PASSWORD=reader-secret \
//!   osixia/openldap:1.5.0
//! docker cp crates/crane-server/tests/fixtures/ldap-seed.ldif crane-ldap:/tmp/seed.ldif
//! docker exec crane-ldap ldapadd -x -H ldap://localhost -D cn=admin,dc=example,dc=org -w admin -f /tmp/seed.ldif
//! CRANE_TEST_LDAP=ldap://127.0.0.1:13890 cargo test -p crane-server --test ldap -- --ignored
//! docker rm -f crane-ldap
//! ```
//!
//! The reader account is the image's read-only user (`cn=reader,dc=example,dc=org`).
//!
//! TLS checks run when `CRANE_TEST_LDAP_CA` names a CA PEM file (StartTLS on
//! `CRANE_TEST_LDAP`, plus `ldaps://` on `CRANE_TEST_LDAPS` when set). The image's bundled
//! certificate has expired, so give it one signed by a throwaway CA (SAN `IP:127.0.0.1`):
//! mount the directory holding `ca.crt`, `ldap.crt` and `ldap.key` at
//! `/container/service/slapd/assets/certs`, add `-p 127.0.0.1:13891:636`
//! `-e LDAP_TLS_CRT_FILENAME=ldap.crt -e LDAP_TLS_KEY_FILENAME=ldap.key`
//! `-e LDAP_TLS_CA_CRT_FILENAME=ca.crt -e LDAP_TLS_VERIFY_CLIENT=never` to `docker run`
//! and `--copy-service` after the image name, then run with
//! `CRANE_TEST_LDAP_CA=<dir>/ca.crt CRANE_TEST_LDAPS=ldaps://127.0.0.1:13891`.

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use clap::Parser;
use crane_core::model::GlobalRole;
use crane_server::config::Config;
use crane_server::state::AppState;
use crane_store::NewUser;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

const ADMIN_PW: &str = "a-very-long-password";

struct App {
    router: axum::Router,
    state: AppState,
}

struct Res {
    status: StatusCode,
    body: Value,
}

async fn app() -> App {
    let config = Config::parse_from(["container-crane"]);
    let store = crane_store::Store::in_memory().await.unwrap();
    let secrets = crane_store::crypto::SecretBox::new(&[3u8; 32]).unwrap();
    let state = AppState::from_parts(config, store, secrets).await.unwrap();
    App { router: crane_server::api::router(state.clone()), state }
}

impl App {
    async fn send(&self, method: &str, path: &str, jwt: Option<&str>, body: Option<Value>) -> Res {
        let mut b = Request::builder().method(method).uri(path).header(header::CONTENT_TYPE, "application/json");
        if let Some(t) = jwt {
            b = b.header(header::AUTHORIZATION, format!("Bearer {t}"));
        }
        let body = body.map(|v| Body::from(v.to_string())).unwrap_or_else(Body::empty);
        let res = self.router.clone().oneshot(b.body(body).unwrap()).await.unwrap();
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        Res { status, body: serde_json::from_slice(&bytes).unwrap_or(Value::Null) }
    }

    async fn login(&self, username: &str, password: &str) -> Res {
        self.send("POST", "/api/auth", None, Some(json!({"Username": username, "Password": password}))).await
    }

    async fn admin_jwt(&self) -> String {
        let token = self.state.setup_token().unwrap().to_owned();
        let req = Request::post("/api/users/admin/init")
            .header(header::CONTENT_TYPE, "application/json")
            .header("X-Setup-Token", token)
            .body(Body::from(json!({"Username": "admin", "Password": ADMIN_PW}).to_string()))
            .unwrap();
        assert_eq!(self.router.clone().oneshot(req).await.unwrap().status(), StatusCode::OK);
        let r = self.login("admin", ADMIN_PW).await;
        assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
        r.body["jwt"].as_str().unwrap().to_owned()
    }

    async fn put_settings(&self, jwt: &str, body: Value) -> Res {
        self.send("PUT", "/api/settings", Some(jwt), Some(body)).await
    }

    async fn auth_log(&self) -> Vec<crane_store::AuthLogEntry> {
        self.state.store().auth_log(&crane_store::LogFilter { limit: 100, ..Default::default() }).await.unwrap()
    }
}

fn ldap_settings(url: &str, password: Option<&str>, auto_create: bool) -> Value {
    let mut s = json!({
        "URLs": [url],
        "ReaderDN": "cn=reader,dc=example,dc=org",
        "StartTLS": false,
        "TLSConfig": {"TLS": false, "TLSSkipVerify": false},
        "SearchSettings": [{
            "BaseDN": "ou=people,dc=example,dc=org",
            "Filter": "(objectClass=inetOrgPerson)",
            "UserNameAttribute": "uid"
        }],
        "GroupSearchSettings": [{
            "GroupBaseDN": "ou=groups,dc=example,dc=org",
            "GroupFilter": "(objectClass=groupOfNames)",
            "GroupAttribute": "member"
        }],
        "AutoCreateUsers": auto_create
    });
    if let Some(p) = password {
        s["Password"] = json!(p);
    }
    s
}

#[tokio::test]
async fn settings_are_admin_only_validated_and_never_return_the_password() {
    let app = app().await;
    let jwt = app.admin_jwt().await;

    // LDAP cannot be switched on without complete settings; OAuth is not a valid method here.
    let r = app.put_settings(&jwt, json!({"AuthenticationMethod": 2})).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{:?}", r.body);
    let r = app.put_settings(&jwt, json!({"AuthenticationMethod": 3})).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let r =
        app.put_settings(&jwt, json!({"LDAPSettings": {"URLs": ["http://dir:389"], "ReaderDN": "cn=reader"}})).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    // Without the reader password LDAP stays off.
    let r = app
        .put_settings(
            &jwt,
            json!({"AuthenticationMethod": 2, "LDAPSettings": ldap_settings("ldap://127.0.0.1:1", None, false)}),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{:?}", r.body);

    let r = app
        .put_settings(
            &jwt,
            json!({"AuthenticationMethod": 2, "LDAPSettings": ldap_settings("127.0.0.1:1", Some("reader-pw"), false)}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    assert_eq!(r.body["AuthenticationMethod"], 2);
    let l = &r.body["LDAPSettings"];
    assert_eq!(l["URLs"][0], "ldap://127.0.0.1:1");
    assert_eq!(l["PasswordSet"], true);
    assert!(l.get("Password").is_none());
    assert!(!r.body.to_string().contains("reader-pw"));

    // A write without the password keeps it; a new server without it is refused.
    let r = app.put_settings(&jwt, json!({"LDAPSettings": {"AutoCreateUsers": true}})).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.body["LDAPSettings"]["PasswordSet"], true);
    assert_eq!(r.body["LDAPSettings"]["AutoCreateUsers"], true);
    let r = app.put_settings(&jwt, json!({"LDAPSettings": {"URLs": ["ldap://elsewhere:389"]}})).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);

    // Public settings report the method for the login page.
    let r = app.send("GET", "/api/settings/public", None, None).await;
    assert_eq!(r.body["AuthenticationMethod"], 2);

    // Standard users can neither read nor test the settings.
    let hash = crane_auth::password::hash("user-password-123").unwrap();
    app.state
        .store()
        .create_user(NewUser { id: None, username: "u".into(), password_hash: Some(hash), role: GlobalRole::User })
        .await
        .unwrap();
    // Switch back to internal to log the standard user in locally.
    assert_eq!(app.put_settings(&jwt, json!({"AuthenticationMethod": 1})).await.status, StatusCode::OK);
    let r = app.login("u", "user-password-123").await;
    let user_jwt = r.body["jwt"].as_str().unwrap().to_owned();
    assert_eq!(app.send("GET", "/api/settings", Some(&user_jwt), None).await.status, StatusCode::FORBIDDEN);
    assert_eq!(
        app.send("POST", "/api/ldap/check", Some(&user_jwt), Some(json!({}))).await.status,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn local_admin_still_signs_in_when_the_directory_is_down() {
    let app = app().await;
    let jwt = app.admin_jwt().await;
    let r = app
        .put_settings(
            &jwt,
            json!({"AuthenticationMethod": 2, "LDAPSettings": ldap_settings("ldap://127.0.0.1:1", Some("pw"), true)}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);

    assert_eq!(app.login("admin", ADMIN_PW).await.status, StatusCode::OK);
    assert_eq!(app.login("admin", "wrong-password").await.status, StatusCode::UNPROCESSABLE_ENTITY);
    // Other accounts go to the directory, which is unreachable.
    assert_eq!(app.login("someone", "pw").await.status, StatusCode::SERVICE_UNAVAILABLE);
    // Empty passwords are refused before the directory is asked.
    assert_eq!(app.login("someone", "").await.status, StatusCode::UNPROCESSABLE_ENTITY);
    let r = app.send("POST", "/api/ldap/check", Some(&jwt), Some(json!({"LDAPSettings": {}}))).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(r.body["message"], "Unable to connect to the LDAP server");
    let log = app.auth_log().await;
    assert!(log.iter().any(|e| e.username == "someone" && e.method == "ldap" && e.reason == "empty password"));
    assert!(log.iter().any(|e| e.username == "admin" && e.method == "password" && e.result == "success"));
}

#[tokio::test]
#[ignore = "needs an OpenLDAP in CRANE_TEST_LDAP (see the module doc)"]
async fn real_directory() {
    if std::env::var_os("CRANE_TEST_LDAP").is_none() {
        eprintln!("CRANE_TEST_LDAP not set; skipping");
        return;
    }
    let url = std::env::var("CRANE_TEST_LDAP").expect("CRANE_TEST_LDAP");
    let app = app().await;
    let jwt = app.admin_jwt().await;

    // Test connection: good reader, then a wrong reader password.
    let r = app
        .send(
            "POST",
            "/api/ldap/check",
            Some(&jwt),
            Some(json!({"LDAPSettings": ldap_settings(&url, Some("reader-secret"), false)})),
        )
        .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{:?}", r.body);
    let r = app
        .send(
            "POST",
            "/api/ldap/check",
            Some(&jwt),
            Some(json!({"LDAPSettings": ldap_settings(&url, Some("nope"), false)})),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    // TLS (optional): StartTLS and ldaps:// with a server certificate signed by a test CA.
    if let Ok(ca_path) = std::env::var("CRANE_TEST_LDAP_CA") {
        let ca = std::fs::read_to_string(ca_path).unwrap();
        let mut targets = vec![(url.clone(), true)];
        if let Ok(ldaps) = std::env::var("CRANE_TEST_LDAPS") {
            targets.push((ldaps, false));
        }
        for (target, start_tls) in targets {
            let mut tls = ldap_settings(&target, Some("reader-secret"), false);
            tls["StartTLS"] = json!(start_tls);
            let check = |s: Value| app.send("POST", "/api/ldap/check", Some(&jwt), Some(json!({"LDAPSettings": s})));
            // Unknown CA: refused.
            let r = check(tls.clone()).await;
            assert_eq!(r.status, StatusCode::BAD_REQUEST, "{target}: {:?}", r.body);
            // Trusted CA: accepted.
            tls["TLSConfig"]["TLSCACert"] = json!(ca);
            let r = check(tls.clone()).await;
            assert_eq!(r.status, StatusCode::NO_CONTENT, "{target}: {:?}", r.body);
            // Verification off: accepted without the CA.
            tls["TLSConfig"]["TLSCACert"] = json!("");
            tls["TLSConfig"]["TLSSkipVerify"] = json!(true);
            let r = check(tls).await;
            assert_eq!(r.status, StatusCode::NO_CONTENT, "{target}: {:?}", r.body);
        }
    }

    let r = app
        .put_settings(
            &jwt,
            json!({"AuthenticationMethod": 2, "LDAPSettings": ldap_settings(&url, Some("reader-secret"), false)}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    // The stored password is used when the check carries none.
    let r = app.send("POST", "/api/ldap/check", Some(&jwt), Some(json!({}))).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{:?}", r.body);

    // Auto-create off: a valid directory user without a local account is rejected.
    let r = app.login("alice", "alice-secret-1").await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(app.state.store().user_by_username("alice").await.is_err());

    // Pre-created (password-less) account: good login, then the failure cases.
    let store = app.state.store();
    let alice = store
        .create_user(NewUser { id: None, username: "alice".into(), password_hash: None, role: GlobalRole::User })
        .await
        .unwrap();
    let devs = store.create_team("Devs").await.unwrap();
    let r = app.login("alice", "alice-secret-1").await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    assert!(r.body["jwt"].is_string());
    assert_eq!(store.teams_of(alice.id).await.unwrap(), vec![devs], "group devs maps to team Devs");
    assert_eq!(app.login("ALICE", "alice-secret-1").await.status, StatusCode::OK);
    assert_eq!(app.login("alice", "wrong").await.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(app.login("alice", "").await.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(app.login("bob", "alice-secret-1").await.status, StatusCode::UNPROCESSABLE_ENTITY);

    // An account bound to a single sign-on identity is not taken over by the directory.
    let dave = store
        .create_user(NewUser { id: None, username: "dave".into(), password_hash: None, role: GlobalRole::User })
        .await
        .unwrap();
    store.add_sso_identity("dave@example.org", Some("github"), dave.id).await.unwrap();
    store.pin_sso_subject("dave@example.org", Some("github"), "gh-42").await.unwrap();
    let r = app.login("dave", "dave-secret-1").await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{:?}", r.body);
    let log = store.auth_log(&crane_store::LogFilter { limit: 5, ..Default::default() }).await.unwrap();
    assert_eq!(log[0].reason, "account is linked to single sign-on", "{log:?}");

    // Injection: wildcards and filter fragments in the username match nothing.
    for evil in ["*", "al*", "alice)(uid=*", "*)(|(uid=*", "alice)(|(objectClass=*"] {
        let r = app.login(evil, "alice-secret-1").await;
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{evil}");
    }

    // Auto-create on: bob is created as a standard user, in the team named like his group.
    let ops = store.create_team("OPS").await.unwrap();
    let r = app.put_settings(&jwt, json!({"LDAPSettings": {"AutoCreateUsers": true}})).await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    let r = app.login("bob", "bob-secret-1").await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    let bob = store.user_by_username("bob").await.unwrap();
    assert_eq!(bob.user.role, GlobalRole::User);
    assert!(bob.password_hash.is_none());
    assert_eq!(store.teams_of(bob.user.id).await.unwrap(), vec![ops]);
    // No environment access: the created user sees no environment.
    let bob_jwt = r.body["jwt"].as_str().unwrap().to_owned();
    let r = app.send("GET", "/api/endpoints", Some(&bob_jwt), None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.body.as_array().map(Vec::len), Some(0));
    // Wrong password with auto-create on creates nothing.
    assert_eq!(app.login("carol", "whatever").await.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(store.user_by_username("carol").await.is_err());

    // The local administrator still uses the local password.
    assert_eq!(app.login("admin", ADMIN_PW).await.status, StatusCode::OK);

    let log = app.auth_log().await;
    assert!(log.iter().any(|e| e.username == "alice" && e.method == "ldap" && e.result == "success"));
    assert!(log.iter().any(|e| e.method == "ldap" && e.reason.contains("not provisioned")));
    assert!(log.iter().any(|e| e.method == "ldap" && e.reason == "bad password"));
}
