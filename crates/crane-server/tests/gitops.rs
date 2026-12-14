//! GitOps sources and workflows (ADR 0017) against a local repository served over
//! (dumb) HTTP with basic auth `u:p`; `--docker-bin /bin/true` stands in for compose.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, StatusCode};
use clap::Parser;
use crane_server::config::Config;
use crane_server::state::AppState;
use serde_json::{Value, json};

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
    let app = crane_server::api::router(state);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    Srv { base, http: reqwest::Client::new() }
}

#[tokio::test]
async fn sources_workflows_and_preview() {
    use reqwest::Method as M;
    let tmp = tempfile::tempdir().unwrap();
    let repo = Repo::new(tmp.path());
    let url = serve_repo(tmp.path().join("served")).await;
    let s = serve(tmp.path()).await;
    let admin = s.login("admin", "admin-password-123").await;
    let (_, env) = s
        .req(
            &admin,
            M::POST,
            "/api/crane/environments",
            Some(json!({"name": "d", "kind": "docker", "url": "unix:///var/run/none.sock"})),
        )
        .await;
    let env_id = env["id"].as_i64().unwrap();

    // A Git stack deployed before any source exists.
    let create = format!("/api/stacks/create/standalone/repository?endpointId={env_id}");
    let stack = json!({"Name": "web", "RepositoryURL": url, "RepositoryReferenceName": "refs/heads/main",
        "ComposeFile": "deploy/compose.yml", "RepositoryAuthentication": true, "RepositoryUsername": "u",
        "RepositoryPassword": "p"});
    let (st, v) = s.req(&admin, M::POST, &create, Some(stack)).await;
    assert_eq!(st, 200, "{v}");
    let stack_id = v["Id"].as_i64().unwrap();
    s.settle(&admin, stack_id).await;
    let commit = git(&repo.work, &["rev-parse", "HEAD"]);

    // Its repository became a private source owned by its creator, with the stack's
    // credentials (the check succeeds) and the stack as its workflow.
    let (st, list) = s.req(&admin, M::GET, "/api/gitops/sources", None).await;
    assert_eq!(st, 200, "{list}");
    assert_eq!(list.as_array().unwrap().len(), 1, "{list}");
    let src = &list[0];
    assert_eq!(
        (&src["name"], &src["type"], &src["usedBy"], &src["environments"]),
        (&json!("repo"), &json!("git"), &json!(1), &json!(1))
    );
    let sid = src["id"].as_i64().unwrap();
    let (_, t) = s.req(&admin, M::POST, &format!("/api/gitops/sources/{sid}/test"), None).await;
    assert_eq!(t, json!({"success": true, "error": ""}));
    let (_, d) = s.req(&admin, M::GET, &format!("/api/gitops/sources/{sid}"), None).await;
    assert_eq!((&d["status"], &d["connection"]["authentication"]["username"]), (&json!("healthy"), &json!("u")), "{d}");
    assert_eq!(d["access"], json!({"public": false, "users": [], "teams": []}));
    assert!(d["lastSync"].as_i64().unwrap() > 0);
    assert!(!d.to_string().contains("\"p\""), "no password served: {d}");
    let (_, again) = s.req(&admin, M::GET, "/api/gitops/sources", None).await;
    assert_eq!(again.as_array().unwrap().len(), 1, "created once");
    assert_eq!(s.req(&admin, M::DELETE, &format!("/api/gitops/sources/{sid}"), None).await.0, 409, "in use");

    // Connection tests of unsaved settings.
    let test = |pw: &str| json!({"url": url, "authentication": {"username": "u", "password": pw}});
    assert_eq!(s.req(&admin, M::POST, "/api/gitops/sources/test", Some(test("p"))).await.1["success"], true);
    let (_, bad) = s.req(&admin, M::POST, "/api/gitops/sources/test", Some(test("nope"))).await;
    assert_eq!(bad["success"], false);
    assert!(!bad["error"].as_str().unwrap().is_empty() && !bad.to_string().contains("nope"), "{bad}");
    let file = json!({"url": "file:///etc"});
    assert_eq!(s.req(&admin, M::POST, "/api/gitops/sources/test", Some(file)).await.1["success"], false);

    // An explicit source: created even when unreachable, with the error recorded.
    let other_url = url.replace("repo.git", "other.git");
    let body = json!({"name": "other", "url": other_url, "interval": "5m",
        "authentication": {"username": "u", "password": "p"}});
    let (st, o) = s.req(&admin, M::POST, "/api/gitops/sources/git", Some(body.clone())).await;
    assert_eq!(st, 201, "{o}");
    assert_eq!((&o["status"], &o["type"], &o["git"]["URL"]), (&json!(2), &json!(1), &json!(other_url)), "{o}");
    assert!(!o["statusError"].as_str().unwrap().is_empty());
    let oid = o["id"].as_i64().unwrap();
    assert_eq!(s.req(&admin, M::POST, "/api/gitops/sources/git", Some(body)).await.0, 409, "name taken");
    let bad_interval = json!({"name": "x", "url": url, "interval": "soon"});
    assert_eq!(s.req(&admin, M::POST, "/api/gitops/sources/git", Some(bad_interval)).await.0, 400);
    // Pointing it at the right repository heals it; the stored password is kept.
    let (st, o) = s.req(&admin, M::PUT, &format!("/api/gitops/sources/{oid}"), Some(json!({"url": url}))).await;
    assert_eq!((st, &o["status"]), (200, &json!(1)), "{o}");
    let (_, sum) = s.req(&admin, M::GET, "/api/gitops/sources/summary", None).await;
    assert_eq!(sum, json!({"healthy": 2, "syncing": 0, "error": 0, "paused": 0, "unknown": 0}));
    let (_, page) = s.req(&admin, M::GET, "/api/gitops/sources?search=oth&sort=name", None).await;
    assert_eq!(page.as_array().map(Vec::len), Some(1));

    // Workflows: one per Git stack.
    let (st, wfs) = s.req(&admin, M::GET, "/api/gitops/workflows", None).await;
    assert_eq!(st, 200, "{wfs}");
    let w = &wfs[0];
    assert_eq!((&w["id"], &w["name"]), (&json!(stack_id), &json!("web")));
    let a = &w["artifacts"][0];
    assert_eq!(
        (&a["type"], &a["platform"], &a["target"]["endpointId"]),
        (&json!("stack"), &json!("dockerStandalone"), &json!(env_id))
    );
    let f = &a["files"][0];
    assert_eq!(
        (&f["path"], &f["ref"], &f["hash"], &f["sourceId"]),
        (&json!("deploy/compose.yml"), &json!("refs/heads/main"), &json!(commit), &json!(sid))
    );
    assert_eq!(
        (&w["status"]["source"]["status"], &w["status"]["artifact"]["status"]),
        (&json!("healthy"), &json!("healthy")),
        "{w}"
    );
    assert_eq!(w["status"]["target"]["status"], "unknown", "never snapshotted");
    let (_, one) = s.req(&admin, M::GET, &format!("/api/gitops/workflows/{stack_id}"), None).await;
    assert_eq!(one["id"], stack_id);
    let (_, sum) = s.req(&admin, M::GET, "/api/gitops/workflows/summary", None).await;
    assert_eq!(sum["unknown"], 1, "worst phase: {sum}");
    let (_, by_src) = s.req(&admin, M::GET, &format!("/api/gitops/sources/{sid}/workflows"), None).await;
    assert_eq!((&by_src[0]["id"], &by_src[0]["gitConfig"]["URL"]), (&json!(stack_id), &json!(url)), "{by_src}");
    let (_, filtered) = s.req(&admin, M::GET, "/api/gitops/workflows?platform=kubernetes", None).await;
    assert_eq!(filtered, json!([]));

    // File preview, with a source's credentials or given ones.
    let prev = |b: Value| s.req(&admin, M::POST, "/api/gitops/repo/file/preview", Some(b));
    let (st, v) = prev(json!({"sourceID": sid, "targetFile": "deploy/compose.yml"})).await;
    assert_eq!(st, 200, "{v}");
    assert!(v["FileContent"].as_str().unwrap().contains("alpine:1"));
    let (st, _) =
        prev(json!({"repository": url, "username": "u", "password": "p", "targetFile": "deploy/compose.yml"})).await;
    assert_eq!(st, 200);
    assert_eq!(prev(json!({"sourceID": sid, "targetFile": "deploy/escape.yml"})).await.0, 404, "symlink out");
    assert_eq!(prev(json!({"sourceID": sid, "targetFile": "../x"})).await.0, 400);

    // Access: private sources are invisible to others until shared.
    let (_, u) = s
        .req(&admin, M::POST, "/api/users", Some(json!({"Username": "dev", "Password": "dev-password-123", "Role": 2})))
        .await;
    let dev = s.login("dev", "dev-password-123").await;
    assert_eq!(s.req(&dev, M::GET, "/api/gitops/sources", None).await.1, json!([]));
    assert_eq!(s.req(&dev, M::GET, &format!("/api/gitops/sources/{oid}"), None).await.0, 404);
    assert_eq!(prev_as(&s, &dev, json!({"sourceID": sid, "targetFile": "deploy/compose.yml"})).await, 404);
    let share = json!({"public": false, "users": [u["Id"]], "teams": []});
    assert_eq!(s.req(&dev, M::PUT, &format!("/api/gitops/sources/{oid}/access"), Some(share.clone())).await.0, 403);
    assert_eq!(s.req(&admin, M::PUT, &format!("/api/gitops/sources/{oid}/access"), Some(share)).await.0, 200);
    let (_, l) = s.req(&dev, M::GET, "/api/gitops/sources", None).await;
    assert_eq!(l.as_array().map(Vec::len), Some(1));
    assert_eq!(s.req(&dev, M::POST, &format!("/api/gitops/sources/{oid}/test"), None).await.1["success"], true);
    let probe = json!({"url": "http://127.0.0.1:1/x.git"});
    assert_eq!(s.req(&dev, M::POST, &format!("/api/gitops/sources/{oid}/test"), Some(probe)).await.0, 403);
    assert_eq!(s.req(&dev, M::PUT, &format!("/api/gitops/sources/{oid}"), Some(json!({"name": "mine"}))).await.0, 403);
    assert_eq!(s.req(&dev, M::DELETE, &format!("/api/gitops/sources/{oid}"), None).await.0, 403);
    assert_eq!(s.req(&dev, M::GET, "/api/gitops/workflows", None).await.1, json!([]), "no access to the environment");
    let admin_only = json!({"name": "a", "url": url, "administratorsOnly": true});
    assert_eq!(s.req(&dev, M::POST, "/api/gitops/sources/git", Some(admin_only)).await.0, 403);

    // A source nobody uses can go, with its secret.
    let (_, o) = s.req(&admin, M::PUT, &format!("/api/gitops/sources/{oid}"), Some(json!({"url": other_url}))).await;
    assert_eq!(o["status"], 2);
    assert_eq!(s.req(&admin, M::DELETE, &format!("/api/gitops/sources/{oid}"), None).await.0, 204);
    assert_eq!(s.req(&admin, M::GET, &format!("/api/gitops/sources/{oid}"), None).await.0, 404);
}

async fn prev_as(s: &Srv, auth: &str, b: Value) -> u16 {
    s.req(auth, reqwest::Method::POST, "/api/gitops/repo/file/preview", Some(b)).await.0
}
