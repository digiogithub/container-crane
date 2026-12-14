//! SSO flow against a local mock of the GitHub endpoints (no external network).

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use axum::routing::{get, post};
use clap::Parser;
use crane_core::model::GlobalRole;
use crane_server::config::Config;
use crane_server::state::AppState;
use crane_store::NewUser;
use serde_json::{Value, json};
use tower::ServiceExt;

/// Starts a mock provider; `emails` is what `/user/emails` returns, `id` the user id.
async fn mock_github(user: Arc<Mutex<(u64, Value)>>) -> String {
    let u1 = user.clone();
    let u2 = user.clone();
    let app = axum::Router::new()
        .route("/token", post(|| async { axum::Json(json!({"access_token": "tok", "token_type": "bearer"})) }))
        .route("/user", get(move || async move { axum::Json(json!({"id": u1.lock().unwrap().0})) }))
        .route("/user/emails", get(move || async move { axum::Json(u2.lock().unwrap().1.clone()) }))
        .route("/user/orgs", get(|| async { axum::Json(json!([{"login": "Acme"}])) }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

struct Setup {
    router: axum::Router,
    state: AppState,
    user: Arc<Mutex<(u64, Value)>>,
}

async fn setup() -> Setup {
    let user = Arc::new(Mutex::new((42u64, json!([{"email": "Ana@Corp.com", "verified": true, "primary": true}]))));
    let base = mock_github(user.clone()).await;
    let config = Config::parse_from([
        "container-crane",
        "--github-client-id",
        "cid",
        "--github-client-secret",
        "secret",
        "--public-url",
        "https://crane.test",
        "--oauth-test-base",
        &base,
    ]);
    let store = crane_store::Store::in_memory().await.unwrap();
    let secrets = crane_store::crypto::SecretBox::new(&[1u8; 32]).unwrap();
    let state = AppState::from_parts(config, store, secrets).await.unwrap();
    Setup { router: crane_server::api::router(state.clone()), state, user }
}

/// Runs login + callback; returns (callback status, Location, Set-Cookie values).
async fn sso_round_trip(s: &Setup) -> (StatusCode, String, Vec<String>) {
    let res = s
        .router
        .clone()
        .oneshot(Request::get("/api/auth/oauth/github/login").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::SEE_OTHER);
    let loc = res.headers()[header::LOCATION].to_str().unwrap().to_owned();
    assert!(loc.contains("code_challenge_method=S256"));
    assert!(loc.contains("redirect_uri=https%3A%2F%2Fcrane.test%2Fapi%2Fauth%2Foauth%2Fgithub%2Fcallback"));
    let state_param = url::Url::parse(&loc).unwrap().query_pairs().find(|(k, _)| k == "state").unwrap().1.into_owned();
    let cookie = res.headers()[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().to_owned();

    let cb = format!("/api/auth/oauth/github/callback?code=abc&state={state_param}");
    let res = s
        .router
        .clone()
        .oneshot(Request::get(cb).header(header::COOKIE, cookie).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let location = res.headers().get(header::LOCATION).map(|v| v.to_str().unwrap().to_owned()).unwrap_or_default();
    let cookies = res.headers().get_all(header::SET_COOKIE).iter().map(|v| v.to_str().unwrap().to_owned()).collect();
    (status, location, cookies)
}

#[tokio::test]
async fn providers_endpoint_lists_github() {
    let s = setup().await;
    let res =
        s.router.clone().oneshot(Request::get("/api/crane/auth/providers").body(Body::empty()).unwrap()).await.unwrap();
    let body: Value =
        serde_json::from_slice(&http_body_util::BodyExt::collect(res.into_body()).await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["providers"][0]["id"], "github");
}

#[tokio::test]
async fn unknown_email_is_rejected_and_nothing_is_created() {
    let s = setup().await;
    let (status, location, cookies) = sso_round_trip(&s).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(location, "/login?error=sso_denied");
    assert!(!cookies.iter().any(|c| c.starts_with("crane_session=")));
    assert!(s.state.store().users().await.unwrap().is_empty());
}

#[tokio::test]
async fn preauthorised_email_logs_in_and_pins_subject() {
    let s = setup().await;
    let u = s
        .state
        .store()
        .create_user(NewUser { id: None, username: "ana".into(), password_hash: None, role: GlobalRole::User })
        .await
        .unwrap();
    s.state.store().add_sso_identity("ana@corp.com", None, u.id).await.unwrap();

    let (status, location, cookies) = sso_round_trip(&s).await;
    assert_eq!((status, location.as_str()), (StatusCode::SEE_OTHER, "/"));
    assert!(cookies.iter().any(|c| c.starts_with("crane_session=") && c.contains("HttpOnly")));
    let ids = s.state.store().sso_identities().await.unwrap();
    assert_eq!(ids[0].subject.as_deref(), Some("42"));

    // Same email, different GitHub account: rejected.
    s.user.lock().unwrap().0 = 99;
    let (_, location, _) = sso_round_trip(&s).await;
    assert_eq!(location, "/login?error=sso_failed");
}

#[tokio::test]
async fn unverified_email_is_ignored() {
    let s = setup().await;
    let u = s
        .state
        .store()
        .create_user(NewUser { id: None, username: "ana".into(), password_hash: None, role: GlobalRole::User })
        .await
        .unwrap();
    s.state.store().add_sso_identity("ana@corp.com", None, u.id).await.unwrap();
    s.user.lock().unwrap().1 = json!([{"email": "ana@corp.com", "verified": false, "primary": true}]);
    let (_, location, _) = sso_round_trip(&s).await;
    assert_eq!(location, "/login?error=sso_denied");
}

#[tokio::test]
async fn forged_state_is_rejected() {
    let s = setup().await;
    let res = s
        .router
        .clone()
        .oneshot(Request::get("/api/auth/oauth/github/callback?code=a&state=forged").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.headers()[header::LOCATION], "/login?error=sso_failed");
}

#[tokio::test]
async fn allow_list_admin_api_requires_admin() {
    let s = setup().await;
    let res =
        s.router.clone().oneshot(Request::get("/api/crane/sso/identities").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

async fn admin_call(s: &Setup, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
    let admin = match s.state.store().user_by_username("root").await {
        Ok(u) => u.user,
        Err(_) => s
            .state
            .store()
            .create_user(NewUser { id: None, username: "root".into(), password_hash: None, role: GlobalRole::Admin })
            .await
            .unwrap(),
    };
    let jwt = s.state.issue_session(&admin).await.unwrap();
    let req = Request::builder()
        .method(method)
        .uri(path)
        .header("Authorization", format!("Bearer {jwt}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.map(|b| b.to_string()).unwrap_or_default()))
        .unwrap();
    let res = s.router.clone().oneshot(req).await.unwrap();
    let st = res.status();
    let bytes = http_body_util::BodyExt::collect(res.into_body()).await.unwrap().to_bytes();
    (st, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

#[tokio::test]
async fn domain_rule_creates_a_request_an_admin_approves() {
    let s = setup().await;
    let (st, v) = admin_call(
        &s,
        "POST",
        "/api/crane/sso/domain-rules",
        Some(json!({"provider": "github", "domain": "corp.com"})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{v}");
    let rule = v["id"].as_i64().unwrap();
    // Disabled by default: nothing happens.
    assert_eq!(sso_round_trip(&s).await.1, "/login?error=sso_denied");
    let bad = json!({"provider": "google", "org": "acme"});
    assert_eq!(
        admin_call(&s, "PUT", &format!("/api/crane/sso/domain-rules/{rule}"), Some(bad)).await.0,
        StatusCode::BAD_REQUEST
    );
    let (_, team) = admin_call(&s, "POST", "/api/teams", Some(json!({"Name": "corp"}))).await;
    let on = json!({"provider": "github", "domain": "corp.com", "enabled": true, "team_id": team["Id"]});
    assert_eq!(admin_call(&s, "PUT", &format!("/api/crane/sso/domain-rules/{rule}"), Some(on)).await.0, StatusCode::OK);

    let (_, location, cookies) = sso_round_trip(&s).await;
    assert_eq!(location, "/login?error=sso_pending");
    assert!(!cookies.iter().any(|c| c.starts_with("crane_session=")));
    let users_before = s.state.store().users().await.unwrap().len();
    let (_, pending) = admin_call(&s, "GET", "/api/crane/sso/pending", None).await;
    assert_eq!(pending[0]["email"], "ana@corp.com", "{pending}");
    let pid = pending[0]["id"].as_i64().unwrap();
    assert_eq!(s.state.store().users().await.unwrap().len(), users_before, "nothing created before approval");

    let (st, v) =
        admin_call(&s, "POST", &format!("/api/crane/sso/pending/{pid}/approve"), Some(json!({"username": "ana"})))
            .await;
    assert_eq!(st, StatusCode::CREATED, "{v}");
    let (_, location, cookies) = sso_round_trip(&s).await;
    assert_eq!(location, "/");
    assert!(cookies.iter().any(|c| c.starts_with("crane_session=")));
    let uid = v["user_id"].as_i64().unwrap();
    assert_eq!(s.state.store().teams_of(uid).await.unwrap(), [team["Id"].as_i64().unwrap()]);
    // The approved account is pinned to this GitHub user.
    s.user.lock().unwrap().0 = 99;
    assert_eq!(sso_round_trip(&s).await.1, "/login?error=sso_failed");
}

#[tokio::test]
async fn organisation_rule_asks_github_for_orgs() {
    let s = setup().await;
    s.user.lock().unwrap().1 = json!([{"email": "ana@home.net", "verified": true, "primary": true}]);
    let rule = json!({"provider": "github", "org": "acme", "enabled": true});
    assert_eq!(admin_call(&s, "POST", "/api/crane/sso/domain-rules", Some(rule)).await.0, StatusCode::CREATED);
    let res = s
        .router
        .clone()
        .oneshot(Request::get("/api/auth/oauth/github/login").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert!(res.headers()[header::LOCATION].to_str().unwrap().contains("read%3Aorg"));
    assert_eq!(sso_round_trip(&s).await.1, "/login?error=sso_pending");
    let (_, pending) = admin_call(&s, "GET", "/api/crane/sso/pending", None).await;
    let pid = pending[0]["id"].as_i64().unwrap();
    assert_eq!(
        admin_call(&s, "DELETE", &format!("/api/crane/sso/pending/{pid}"), None).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(admin_call(&s, "GET", "/api/crane/sso/pending", None).await.1, json!([]));
}

/// A generic OpenID Connect provider: discovery plus a token endpoint returning an ID
/// token for the nonce of the last authorize request.
async fn mock_oidc(nonce: Arc<Mutex<String>>, verified: bool) -> String {
    use base64::Engine;
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    let b1 = base.clone();
    let b2 = base.clone();
    let app = axum::Router::new()
        .route(
            "/.well-known/openid-configuration",
            get(move || {
                let b = b1.clone();
                async move {
                    axum::Json(json!({"issuer": b, "authorization_endpoint": format!("{b}/auth"), "token_endpoint": format!("{b}/token")}))
                }
            }),
        )
        .route(
            "/token",
            post(move || {
                let (b, n) = (b2.clone(), nonce.lock().unwrap().clone());
                async move {
                    let enc = |v: Value| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v.to_string());
                    let claims = json!({"iss": b, "aud": "oidc-client", "sub": "kc-7", "exp": 4102444800u64,
                        "nonce": n, "email": "Ana@Corp.com", "email_verified": verified});
                    let tok = format!("{}.{}.sig", enc(json!({"alg": "RS256"})), enc(claims));
                    axum::Json(json!({"access_token": "a", "id_token": tok, "token_type": "Bearer"}))
                }
            }),
        );
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    base
}

async fn oidc_setup(verified: bool) -> (axum::Router, AppState, Arc<Mutex<String>>) {
    let nonce = Arc::new(Mutex::new(String::new()));
    let issuer = mock_oidc(nonce.clone(), verified).await;
    let config = Config::parse_from([
        "container-crane",
        "--oidc-issuer",
        &issuer,
        "--oidc-client-id",
        "oidc-client",
        "--oidc-client-secret",
        "s",
        "--oidc-name",
        "Corp login",
        "--public-url",
        "https://crane.test",
        "--oauth-test-base",
        "http://127.0.0.1:1",
    ]);
    let store = crane_store::Store::in_memory().await.unwrap();
    let state =
        AppState::from_parts(config, store, crane_store::crypto::SecretBox::new(&[1u8; 32]).unwrap()).await.unwrap();
    (crane_server::api::router(state.clone()), state, nonce)
}

async fn oidc_round_trip(router: &axum::Router, nonce: &Arc<Mutex<String>>) -> String {
    let res =
        router.clone().oneshot(Request::get("/api/auth/oauth/oidc/login").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(res.status(), StatusCode::SEE_OTHER);
    let loc = url::Url::parse(res.headers()[header::LOCATION].to_str().unwrap()).unwrap();
    assert!(loc.path().ends_with("/auth"), "{loc}");
    let q: std::collections::HashMap<_, _> = loc.query_pairs().into_owned().collect();
    assert_eq!(q["scope"], "openid email profile");
    *nonce.lock().unwrap() = q["nonce"].clone();
    let cookie = res.headers()[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().to_owned();
    let cb = format!("/api/auth/oauth/oidc/callback?code=c&state={}", q["state"]);
    let res = router
        .clone()
        .oneshot(Request::get(cb).header(header::COOKIE, cookie).body(Body::empty()).unwrap())
        .await
        .unwrap();
    res.headers().get(header::LOCATION).map(|v| v.to_str().unwrap().to_owned()).unwrap_or_default()
}

#[tokio::test]
async fn generic_oidc_provider_uses_discovery_and_the_allow_list() {
    let (router, state, nonce) = oidc_setup(true).await;
    let res =
        router.clone().oneshot(Request::get("/api/crane/auth/providers").body(Body::empty()).unwrap()).await.unwrap();
    let body: Value =
        serde_json::from_slice(&http_body_util::BodyExt::collect(res.into_body()).await.unwrap().to_bytes()).unwrap();
    assert_eq!(
        (body["providers"][0]["id"].as_str(), body["providers"][0]["name"].as_str()),
        (Some("oidc"), Some("Corp login"))
    );
    assert_eq!(oidc_round_trip(&router, &nonce).await, "/login?error=sso_denied");
    let u = state
        .store()
        .create_user(NewUser { id: None, username: "ana".into(), password_hash: None, role: GlobalRole::User })
        .await
        .unwrap();
    state.store().add_sso_identity("ana@corp.com", Some("oidc"), u.id).await.unwrap();
    assert_eq!(oidc_round_trip(&router, &nonce).await, "/");
    assert_eq!(state.store().sso_identities().await.unwrap()[0].subject.as_deref(), Some("kc-7"));
}

#[tokio::test]
async fn generic_oidc_ignores_unverified_emails() {
    let (router, state, nonce) = oidc_setup(false).await;
    let u = state
        .store()
        .create_user(NewUser { id: None, username: "ana".into(), password_hash: None, role: GlobalRole::User })
        .await
        .unwrap();
    state.store().add_sso_identity("ana@corp.com", None, u.id).await.unwrap();
    assert_eq!(oidc_round_trip(&router, &nonce).await, "/login?error=sso_denied");
}
