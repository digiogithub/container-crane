//! App templates from a local document and custom templates (string, file, Git, access).

use std::path::{Path, PathBuf};
use std::process::Command;

use axum::body::Body;
use axum::extract::{Path as UrlPath, State};
use axum::http::{Request, StatusCode};
use clap::Parser;
use crane_server::config::Config;
use crane_server::state::AppState;
use serde_json::{Value, json};
use tower::ServiceExt;

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "init.defaultBranch=main"])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

/// Serves `root` statically (templates document and a dumb-HTTP git repository).
async fn serve(root: PathBuf) -> String {
    async fn file(State(root): State<PathBuf>, UrlPath(path): UrlPath<String>) -> (StatusCode, Vec<u8>) {
        if path.split('/').any(|s| s == "..") {
            return (StatusCode::BAD_REQUEST, vec![]);
        }
        match std::fs::read(root.join(&path)) {
            Ok(b) => (StatusCode::OK, b),
            Err(_) => (StatusCode::NOT_FOUND, vec![]),
        }
    }
    let app = axum::Router::new().route("/{*path}", axum::routing::get(file)).with_state(root);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    base
}

async fn call(app: &axum::Router, method: &str, path: &str, auth: &str, body: Option<Value>) -> (StatusCode, Value) {
    let mut b = Request::builder().method(method).uri(path).header("content-type", "application/json");
    if !auth.is_empty() {
        b = b.header("Authorization", format!("Bearer {auth}"));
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

async fn login(app: &axum::Router, user: &str, pw: &str) -> String {
    let (s, v) = call(app, "POST", "/api/auth", "", Some(json!({"Username": user, "Password": pw}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v["jwt"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn app_and_custom_templates() {
    let tmp = tempfile::tempdir().unwrap();
    // A repository with a compose file, served next to the templates document.
    let (work, served) = (tmp.path().join("work"), tmp.path().join("served"));
    std::fs::create_dir_all(work.join("stacks")).unwrap();
    std::fs::write(work.join("stacks/web.yml"), "services:\n  web:\n    image: nginx\n").unwrap();
    git(&work, &["init", "-q"]);
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-q", "-m", "init"]);
    std::fs::create_dir_all(&served).unwrap();
    git(tmp.path(), &["clone", "-q", "--bare", work.to_str().unwrap(), served.join("repo.git").to_str().unwrap()]);
    git(&served.join("repo.git"), &["update-server-info"]);
    let base = serve(served.clone()).await;
    let repo = format!("{base}/repo.git");
    std::fs::write(
        served.join("templates.json"),
        json!({"version": "3", "templates": [
            {"type": 1, "title": "Redis", "image": "redis:7", "categories": ["db"]},
            {"type": 3, "title": "Web stack", "repository": {"url": repo, "stackfile": "stacks/web.yml"}},
            {"type": 1, "title": "Admin tool", "image": "x", "administrator_only": true}
        ]})
        .to_string(),
    )
    .unwrap();

    let data = tmp.path().join("data");
    let config = Config::parse_from(["container-crane", "--data", data.to_str().unwrap(), "--no-setup-token"]);
    let state = AppState::open(config).await.unwrap();
    let app = crane_server::api::router(state);
    let creds = json!({"Username": "root", "Password": "a-very-long-password"});
    assert!(call(&app, "POST", "/api/users/admin/init", "", Some(creds)).await.0.is_success());
    let admin = login(&app, "root", "a-very-long-password").await;
    for name in ["dev", "other"] {
        let (s, _) = call(
            &app,
            "POST",
            "/api/users",
            &admin,
            Some(json!({"Username": name, "Password": "user-password-123", "Role": 2})),
        )
        .await;
        assert!(s.is_success());
    }
    let dev = login(&app, "dev", "user-password-123").await;
    let other = login(&app, "other", "user-password-123").await;

    // No URL configured: no app templates.
    let (_, t) = call(&app, "GET", "/api/templates", &dev, None).await;
    assert_eq!(t["templates"], json!([]));
    let (s, _) =
        call(&app, "PUT", "/api/settings", &admin, Some(json!({"TemplatesURL": format!("{base}/templates.json")})))
            .await;
    assert_eq!(s, StatusCode::OK);
    let (_, t) = call(&app, "GET", "/api/templates", &dev, None).await;
    let titles: Vec<&str> = t["templates"].as_array().unwrap().iter().map(|t| t["title"].as_str().unwrap()).collect();
    assert_eq!(titles, ["Redis", "Web stack"], "administrator_only hidden");
    assert_eq!(t["templates"][1]["id"], 2);
    let (_, t) = call(&app, "GET", "/api/templates", &admin, None).await;
    assert_eq!(t["templates"].as_array().unwrap().len(), 3);
    let (s, f) = call(&app, "POST", "/api/templates/2/file", &dev, None).await;
    assert_eq!(s, StatusCode::OK, "{f}");
    assert!(f["FileContent"].as_str().unwrap().contains("nginx"));
    assert_eq!(call(&app, "POST", "/api/templates/3/file", &dev, None).await.0, StatusCode::NOT_FOUND);

    // Custom templates: a user's own is private, an administrator's public.
    let (s, mine) = call(
        &app,
        "POST",
        "/api/custom_templates/create/string",
        &dev,
        Some(json!({"Title": "mine", "Description": "d", "Type": 2, "FileContent": "services: {}\n",
                    "Variables": [{"name": "PORT", "label": "Port", "defaultValue": "80"}]})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{mine}");
    assert_eq!(mine["Variables"][0]["defaultValue"], "80", "variable keys kept as sent");
    let mine_id = mine["Id"].as_i64().unwrap();
    let (s, shared) = call(
        &app,
        "POST",
        "/api/custom_templates/create/repository",
        &admin,
        Some(json!({"Title": "from git", "Description": "d", "Type": 2, "RepositoryURL": repo,
                    "ComposeFilePathInRepository": "stacks/web.yml"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{shared}");
    assert!(shared["ResourceControl"]["Public"].as_bool().unwrap());
    let shared_id = shared["Id"].as_i64().unwrap();

    let ids = |v: &Value| v.as_array().unwrap().iter().map(|t| t["Id"].as_i64().unwrap()).collect::<Vec<_>>();
    assert_eq!(ids(&call(&app, "GET", "/api/custom_templates", &dev, None).await.1), [mine_id, shared_id]);
    assert_eq!(ids(&call(&app, "GET", "/api/custom_templates", &other, None).await.1), [shared_id]);
    assert_eq!(ids(&call(&app, "GET", "/api/custom_templates?type=1", &admin, None).await.1), Vec::<i64>::new());
    let path = format!("/api/custom_templates/{mine_id}");
    assert_eq!(call(&app, "GET", &path, &other, None).await.0, StatusCode::NOT_FOUND);
    let (_, f) = call(&app, "GET", &format!("/api/custom_templates/{shared_id}/file"), &other, None).await;
    assert!(f["FileContent"].as_str().unwrap().contains("nginx"), "{f}");
    let (s, _) = call(&app, "PUT", &format!("/api/custom_templates/{shared_id}/git_fetch"), &other, None).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "only its author or an administrator");
    let (s, f) = call(&app, "PUT", &format!("/api/custom_templates/{shared_id}/git_fetch"), &admin, None).await;
    assert_eq!(s, StatusCode::OK, "{f}");

    // Updates and validation.
    let (s, u) = call(
        &app,
        "PUT",
        &path,
        &dev,
        Some(json!({"Title": "mine2", "Description": "d", "Type": 2, "FileContent": "services:\n  a: {}\n"})),
    )
    .await;
    assert_eq!((s, u["Title"].as_str()), (StatusCode::OK, Some("mine2")));
    let (_, f) = call(&app, "GET", &format!("{path}/file"), &dev, None).await;
    assert!(f["FileContent"].as_str().unwrap().contains("a: {}"));
    let (s, _) = call(
        &app,
        "POST",
        "/api/custom_templates/create/string",
        &dev,
        Some(json!({"Title": "x", "Description": "d", "Type": 9, "FileContent": "a"})),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = call(&app, "POST", "/api/custom_templates/create/repository", &dev, Some(json!({"Title": "x", "Description": "d", "Type": 2, "RepositoryURL": "file:///etc", "ComposeFilePathInRepository": "a"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "only http(s) remotes");

    // Deleting removes it for everyone.
    assert_eq!(call(&app, "DELETE", &path, &other, None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(call(&app, "DELETE", &path, &dev, None).await.0, StatusCode::NO_CONTENT);
    assert!(!data.join(format!("custom_templates/{mine_id}")).exists());
}
