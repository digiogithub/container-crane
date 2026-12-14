//! Git-backed stacks against a local repository served over (dumb) HTTP with basic
//! auth. `--docker-bin /bin/true` stands in for compose so no Docker is needed.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, StatusCode};
use clap::Parser;
use crane_server::config::Config;
use crane_server::state::AppState;
use serde_json::{Value, json};

const HOOK: &str = "9f0c2d4e-1b2a-4c3d-8e9f-0a1b2c3d4e5f";

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "init.defaultBranch=main"])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

struct Repo {
    work: PathBuf,
    bare: PathBuf,
}

impl Repo {
    fn new(root: &Path) -> Repo {
        let work = root.join("work");
        std::fs::create_dir_all(work.join("deploy")).unwrap();
        git(&work, &["init", "-q"]);
        let r = Repo { work, bare: root.join("served/repo.git") };
        r.commit("services:\n  app:\n    image: alpine:1\n");
        std::os::unix::fs::symlink("/etc/hostname", r.work.join("deploy/escape.yml")).unwrap();
        git(&r.work, &["add", "-A"]);
        git(&r.work, &["commit", "-q", "-m", "symlink"]);
        git(root, &["clone", "-q", "--bare", r.work.to_str().unwrap(), r.bare.to_str().unwrap()]);
        git(&r.bare, &["update-server-info"]);
        r
    }

    fn commit(&self, content: &str) -> String {
        std::fs::write(self.work.join("deploy/compose.yml"), content).unwrap();
        git(&self.work, &["add", "-A"]);
        git(&self.work, &["commit", "-q", "-m", "change"]);
        git(&self.work, &["rev-parse", "HEAD"])
    }

    fn push(&self) {
        if self.bare.exists() {
            git(&self.work, &["push", "-q", self.bare.to_str().unwrap(), "main"]);
            git(&self.bare, &["update-server-info"]);
        }
    }
}

/// Static files under `root` behind basic auth `u:p` (dumb HTTP git protocol).
async fn serve_repo(root: PathBuf) -> String {
    async fn file(
        State(root): State<PathBuf>,
        UrlPath(path): UrlPath<String>,
        headers: HeaderMap,
    ) -> (StatusCode, Vec<u8>) {
        use base64::Engine as _;
        let expected = format!("Basic {}", base64::engine::general_purpose::STANDARD.encode("u:p"));
        if headers.get("authorization").and_then(|v| v.to_str().ok()) != Some(expected.as_str()) {
            return (StatusCode::UNAUTHORIZED, vec![]);
        }
        if path.split('/').any(|s| s == "..") {
            return (StatusCode::BAD_REQUEST, vec![]);
        }
        match std::fs::read(root.join(&path)) {
            Ok(b) => (StatusCode::OK, b),
            Err(_) => (StatusCode::NOT_FOUND, vec![]),
        }
    }
    let app = axum::Router::new().route("/{*path}", axum::routing::get(file)).with_state(root).layer(
        axum::middleware::from_fn(|req: axum::extract::Request, next: axum::middleware::Next| async move {
            let mut res = next.run(req).await;
            if res.status() == StatusCode::UNAUTHORIZED {
                res.headers_mut().insert("www-authenticate", "Basic realm=\"t\"".parse().unwrap());
            }
            res
        }),
    );
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://127.0.0.1:{}/repo.git", l.local_addr().unwrap().port());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    url
}

struct Srv {
    base: String,
    http: reqwest::Client,
    state: AppState,
}

impl Srv {
    async fn req(&self, auth: &str, method: reqwest::Method, path: &str, body: Option<Value>) -> (u16, Value) {
        let mut r = self.http.request(method, format!("{}{path}", self.base));
        if !auth.is_empty() {
            r = r.header("Authorization", auth);
        }
        if let Some(b) = body {
            r = r.json(&b);
        }
        let res = r.send().await.unwrap();
        let status = res.status().as_u16();
        (status, res.json().await.unwrap_or(Value::Null))
    }

    async fn login(&self, user: &str, pw: &str) -> String {
        let (_, v) =
            self.req("", reqwest::Method::POST, "/api/auth", Some(json!({"username": user, "password": pw}))).await;
        format!("Bearer {}", v["jwt"].as_str().unwrap())
    }

    async fn settle(&self, auth: &str, id: i64) -> Value {
        for _ in 0..80 {
            let (_, s) = self.req(auth, reqwest::Method::GET, &format!("/api/stacks/{id}"), None).await;
            if s["Status"] != 3 {
                return s;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("stack {id} stayed deploying");
    }
}

async fn serve(dir: &Path) -> Srv {
    let pw = dir.join("pw");
    std::fs::write(&pw, "admin-password-123").unwrap();
    let config = Config::parse_from([
        "container-crane",
        "--data",
        dir.join("data").to_str().unwrap(),
        "--admin-password-file",
        pw.to_str().unwrap(),
        "--docker-bin",
        "/bin/true",
    ]);
    let store = crane_store::Store::in_memory().await.unwrap();
    let secrets = crane_store::crypto::SecretBox::new(&[7u8; 32]).unwrap();
    let state = AppState::from_parts(config, store, secrets).await.unwrap();
    let app = crane_server::api::router(state.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    Srv { base, http: reqwest::Client::new(), state }
}

#[tokio::test]
async fn git_stack_create_webhook_redeploy_and_auto_update() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = Repo::new(tmp.path());
    let url = serve_repo(tmp.path().join("served")).await;
    let s = serve(tmp.path()).await;
    let admin = s.login("admin", "admin-password-123").await;
    let (_, env) = s
        .req(
            &admin,
            reqwest::Method::POST,
            "/api/crane/environments",
            Some(json!({"name": "d", "kind": "docker", "url": "unix:///var/run/none.sock"})),
        )
        .await;
    let env_id = env["id"].as_i64().unwrap();
    let create = format!("/api/stacks/create/standalone/repository?endpointId={env_id}");
    let body = |file: &str, pw: &str| {
        json!({
            "Name": "gitweb", "RepositoryURL": url, "RepositoryReferenceName": "refs/heads/main",
            "ComposeFile": file, "RepositoryAuthentication": true, "RepositoryUsername": "u",
            "RepositoryPassword": pw, "Env": [{"name": "TAG", "value": "1"}],
            "AutoUpdate": {"Webhook": HOOK}
        })
    };

    // Wrong credentials, path escapes and symlinks out of the repository are refused,
    // and nothing is left behind.
    let (st, e) = s.req(&admin, reqwest::Method::POST, &create, Some(body("deploy/compose.yml", "wrong"))).await;
    assert_eq!(st, 400, "{e}");
    assert!(!e.to_string().contains("wrong"), "password leaked: {e}");
    for bad in ["../compose.yml", "deploy/escape.yml", "deploy/missing.yml"] {
        let (st, e) = s.req(&admin, reqwest::Method::POST, &create, Some(body(bad, "p"))).await;
        assert_eq!(st, 400, "{bad}: {e}");
    }
    let (_, list) = s.req(&admin, reqwest::Method::GET, "/api/stacks", None).await;
    assert_eq!(list.as_array().unwrap().len(), 0);
    let file_url = json!({"Name": "x", "RepositoryURL": "file:///etc", "ComposeFile": "a.yml"});
    assert_eq!(s.req(&admin, reqwest::Method::POST, &create, Some(file_url)).await.0, 400);

    let commit1 = git(&repo.work, &["rev-parse", "HEAD"]);
    let (st, stack) = s.req(&admin, reqwest::Method::POST, &create, Some(body("deploy/compose.yml", "p"))).await;
    assert_eq!(st, 200, "{stack}");
    let id = stack["Id"].as_i64().unwrap();
    assert_eq!(stack["EntryPoint"], "deploy/compose.yml");
    assert_eq!(stack["GitConfig"]["ConfigHash"], commit1.as_str());
    assert_eq!(stack["GitConfig"]["Authentication"]["Username"], "u");
    assert_eq!(stack["GitConfig"]["Authentication"]["Password"], "");
    assert_eq!(stack["Webhook"], HOOK);
    assert_eq!(s.settle(&admin, id).await["Status"], 1);
    let (_, f) = s.req(&admin, reqwest::Method::GET, &format!("/api/stacks/{id}/file"), None).await;
    assert!(f["StackFileContent"].as_str().unwrap().contains("alpine:1"));
    // The file comes from git: editing it in place is refused.
    let (st, _) = s
        .req(&admin, reqwest::Method::PUT, &format!("/api/stacks/{id}"), Some(json!({"StackFileContent": "x: 1"})))
        .await;
    assert_eq!(st, 400);

    // Webhook: pull and redeploy.
    let commit2 = repo.commit("services:\n  app:\n    image: alpine:2\n");
    repo.push();
    assert_eq!(
        s.req("", reqwest::Method::POST, "/api/stacks/webhooks/00000000-0000-0000-0000-000000000000", None).await.0,
        404
    );
    let (st, _) = s.req("", reqwest::Method::POST, &format!("/api/stacks/webhooks/{HOOK}"), None).await;
    assert_eq!(st, 204);
    let got = s.settle(&admin, id).await;
    assert_eq!(got["GitConfig"]["ConfigHash"], commit2.as_str());
    let (_, f) = s.req(&admin, reqwest::Method::GET, &format!("/api/stacks/{id}/file"), None).await;
    assert!(f["StackFileContent"].as_str().unwrap().contains("alpine:2"));

    // Explicit redeploy with a new environment.
    let (st, r) = s
        .req(
            &admin,
            reqwest::Method::PUT,
            &format!("/api/stacks/{id}/git/redeploy"),
            Some(json!({"Env": [{"name": "TAG", "value": "2"}]})),
        )
        .await;
    assert_eq!(st, 200, "{r}");
    assert_eq!(s.settle(&admin, id).await["Env"][0]["value"], "2");

    // Auto-update: interval set, remote moves, the job redeploys.
    let (st, r) = s
        .req(
            &admin,
            reqwest::Method::POST,
            &format!("/api/stacks/{id}/git"),
            Some(json!({"AutoUpdate": {"Interval": "1m", "Webhook": HOOK}})),
        )
        .await;
    assert_eq!((st, r["AutoUpdate"]["Interval"].as_str()), (200, Some("1m")), "{r}");
    let commit3 = repo.commit("services:\n  app:\n    image: alpine:3\n");
    repo.push();
    crane_server::api::stacks::auto_update_tick(&s.state).await;
    assert_eq!(s.settle(&admin, id).await["GitConfig"]["ConfigHash"], commit3.as_str());

    // Unattended redeploys use the deploying user's current permissions.
    let (_, u) = s
        .req(
            &admin,
            reqwest::Method::POST,
            "/api/users",
            Some(json!({"Username": "dev", "Password": "dev-password-123", "Role": 2})),
        )
        .await;
    let (_, b) = s
        .req(
            &admin,
            reqwest::Method::POST,
            "/api/crane/role-bindings",
            Some(json!({"subject": {"kind": "user", "id": u["Id"]}, "scope": {"kind": "environment", "id": env_id}, "role": "standard_user"})),
        )
        .await;
    let dev = s.login("dev", "dev-password-123").await;
    // The administrator's stack is not the standard user's until it is shared.
    let redeploy = format!("/api/stacks/{id}/git/redeploy");
    assert_eq!(s.req(&dev, reqwest::Method::PUT, &redeploy, Some(json!({}))).await.0, 403);
    let (_, list) = s.req(&dev, reqwest::Method::GET, "/api/stacks", None).await;
    assert_eq!(list.as_array().unwrap().len(), 0);
    let (st, rc) = s
        .req(
            &admin,
            reqwest::Method::POST,
            "/api/resource_controls",
            Some(json!({"ResourceID": format!("{env_id}_gitweb"), "Type": 6, "Users": [u["Id"]]})),
        )
        .await;
    assert_eq!(st, 200, "{rc}");
    let (st, _) = s.req(&dev, reqwest::Method::PUT, &redeploy, Some(json!({}))).await;
    assert_eq!(st, 200);
    s.settle(&admin, id).await;
    s.req(&admin, reqwest::Method::DELETE, &format!("/api/crane/role-bindings/{}", b["id"]), None).await;
    let (st, _) = s.req("", reqwest::Method::POST, &format!("/api/stacks/webhooks/{HOOK}"), None).await;
    assert_eq!(st, 403);

    let (st, _) = s.req(&admin, reqwest::Method::DELETE, &format!("/api/stacks/{id}"), None).await;
    assert_eq!(st, 204);
    assert!(!tmp.path().join(format!("data/compose/{id}")).exists());
}

/// Kubernetes manifest from git: create, redeploy with prune, delete.
/// Needs `CRANE_TEST_KUBECONFIG` (throwaway cluster); uses namespace `default`.
#[tokio::test]
#[ignore = "needs CRANE_TEST_KUBECONFIG pointing at a throwaway cluster"]
async fn git_kubernetes_stack_with_prune() {
    if std::env::var_os("CRANE_TEST_KUBECONFIG").is_none() {
        eprintln!("CRANE_TEST_KUBECONFIG not set; skipping");
        return;
    }
    let kubeconfig =
        std::fs::read_to_string(std::env::var("CRANE_TEST_KUBECONFIG").expect("CRANE_TEST_KUBECONFIG")).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let repo = Repo::new(tmp.path());
    let cm = |name: &str| format!("apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: {name}\ndata:\n  k: v\n");
    std::fs::write(repo.work.join("deploy/k8s.yml"), format!("{}---\n{}", cm("crane-git-a"), cm("crane-git-b")))
        .unwrap();
    git(&repo.work, &["add", "-A"]);
    git(&repo.work, &["commit", "-q", "-m", "k8s"]);
    repo.push();
    let url = serve_repo(tmp.path().join("served")).await;
    let s = serve(tmp.path()).await;
    let admin = s.login("admin", "admin-password-123").await;
    let (_, env) = s
        .req(
            &admin,
            reqwest::Method::POST,
            "/api/crane/environments",
            Some(json!({"name": "k", "kind": "kubernetes_kubeconfig", "url": "", "kubeconfig": kubeconfig})),
        )
        .await;
    let env_id = env["id"].as_i64().unwrap();
    let (st, stack) = s
        .req(
            &admin,
            reqwest::Method::POST,
            &format!("/api/stacks/create/kubernetes/repository?endpointId={env_id}"),
            Some(json!({"StackName": "crane-git-k8s", "Namespace": "default", "RepositoryURL": url, "ManifestFile": "deploy/k8s.yml",
                        "RepositoryAuthentication": true, "RepositoryUsername": "u", "RepositoryPassword": "p"})),
        )
        .await;
    assert_eq!(st, 200, "{stack}");
    let id = stack["Id"].as_i64().unwrap();
    let cm_path = |n: &str| format!("/api/endpoints/{env_id}/kubernetes/api/v1/namespaces/default/configmaps/{n}");
    assert_eq!(s.req(&admin, reqwest::Method::GET, &cm_path("crane-git-b"), None).await.0, 200);

    std::fs::write(repo.work.join("deploy/k8s.yml"), cm("crane-git-a")).unwrap();
    git(&repo.work, &["commit", "-q", "-am", "drop b"]);
    repo.push();
    let (st, r) = s
        .req(&admin, reqwest::Method::PUT, &format!("/api/stacks/{id}/git/redeploy"), Some(json!({"Prune": true})))
        .await;
    assert_eq!(st, 200, "{r}");
    assert_eq!(s.req(&admin, reqwest::Method::GET, &cm_path("crane-git-b"), None).await.0, 404);
    assert_eq!(s.req(&admin, reqwest::Method::GET, &cm_path("crane-git-a"), None).await.0, 200);

    assert_eq!(s.req(&admin, reqwest::Method::DELETE, &format!("/api/stacks/{id}"), None).await.0, 204);
    assert_eq!(s.req(&admin, reqwest::Method::GET, &cm_path("crane-git-a"), None).await.0, 404);
}
