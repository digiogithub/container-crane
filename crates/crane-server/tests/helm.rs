//! Helm: user repositories and chart browsing (a fake `helm` records its arguments),
//! and, ignored, real releases against a throwaway cluster with a locally served chart.

use std::path::{Path, PathBuf};

use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use clap::Parser;
use crane_server::config::Config;
use crane_server::state::AppState;
use serde_json::{Value, json};

/// Serves `root` statically.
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

struct Srv {
    base: String,
    http: reqwest::Client,
}

impl Srv {
    async fn start(args: &[&str]) -> (Srv, AppState) {
        let mut all = vec!["container-crane"];
        all.extend_from_slice(args);
        let config = Config::parse_from(all);
        let store = crane_store::Store::in_memory().await.unwrap();
        let state = AppState::from_parts(config, store, crane_store::crypto::SecretBox::new(&[3u8; 32]).unwrap())
            .await
            .unwrap();
        let app = crane_server::api::router(state.clone());
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        (Srv { base, http: reqwest::Client::new() }, state)
    }

    async fn req(&self, auth: &str, method: reqwest::Method, path: &str, body: Option<Value>) -> (u16, String) {
        let mut r = self.http.request(method, format!("{}{path}", self.base));
        if !auth.is_empty() {
            r = r.header("Authorization", auth);
        }
        if let Some(b) = body {
            r = r.json(&b);
        }
        let res = r.send().await.unwrap();
        (res.status().as_u16(), res.text().await.unwrap())
    }

    async fn json(&self, auth: &str, method: reqwest::Method, path: &str, body: Option<Value>) -> (u16, Value) {
        let (s, t) = self.req(auth, method, path, body).await;
        (s, serde_json::from_str(&t).unwrap_or(Value::Null))
    }

    async fn login(&self, user: &str, pw: &str) -> String {
        let (s, v) =
            self.json("", reqwest::Method::POST, "/api/auth", Some(json!({"Username": user, "Password": pw}))).await;
        assert_eq!(s, 200, "{v}");
        format!("Bearer {}", v["jwt"].as_str().unwrap())
    }
}

fn admin_args(dir: &Path) -> PathBuf {
    let pw = dir.join("pw");
    std::fs::write(&pw, "admin-password-123").unwrap();
    pw
}

#[tokio::test]
async fn repositories_and_chart_browsing() {
    let tmp = tempfile::tempdir().unwrap();
    let served = tmp.path().join("served");
    std::fs::create_dir_all(served.join("charts")).unwrap();
    std::fs::write(
        served.join("charts/index.yaml"),
        "apiVersion: v1\nentries:\n  demo:\n  - name: demo\n    version: 0.1.0\n    urls: [demo-0.1.0.tgz]\n",
    )
    .unwrap();
    let base = serve(served).await;
    let repo = format!("{base}/charts");
    // A fake helm that prints its arguments.
    let fake = tmp.path().join("helm");
    std::fs::write(&fake, "#!/bin/sh\necho \"$@\"\n").unwrap();
    std::fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let pw = admin_args(tmp.path());
    let (s, _) = Srv::start(&[
        "--admin-password-file",
        pw.to_str().unwrap(),
        "--helm-bin",
        fake.to_str().unwrap(),
        "--helm-repository",
        "https://global.example/charts",
    ])
    .await;
    let admin = s.login("admin", "admin-password-123").await;
    let (_, u) = s
        .json(
            &admin,
            reqwest::Method::POST,
            "/api/users",
            Some(json!({"Username": "dev", "Password": "dev-password-123", "Role": 2})),
        )
        .await;
    let uid = u["Id"].as_i64().unwrap();
    let dev = s.login("dev", "dev-password-123").await;
    let repos = format!("/api/users/{uid}/helm/repositories");

    let (_, r) = s.json(&dev, reqwest::Method::GET, &repos, None).await;
    assert_eq!(r, json!({"GlobalRepository": "https://global.example/charts", "UserRepositories": []}));
    // Browsing a repository the user did not add is refused (no fetching arbitrary URLs).
    let q = format!("/api/templates/helm?repo={repo}");
    assert_eq!(s.req(&dev, reqwest::Method::GET, &q, None).await.0, 403);
    let (st, _) = s.json(&dev, reqwest::Method::POST, &repos, Some(json!({"url": format!("{base}/nothing")}))).await;
    assert_eq!(st, 400, "not a Helm repository");
    let (st, added) = s.json(&dev, reqwest::Method::POST, &repos, Some(json!({"URL": format!("{repo}/")}))).await;
    assert_eq!(st, 200, "{added}");
    assert_eq!(added["URL"], repo.as_str());
    let (st, index) = s.json(&dev, reqwest::Method::GET, &q, None).await;
    assert_eq!(st, 200);
    assert_eq!(index["entries"]["demo"][0]["version"], "0.1.0");

    // Chart information goes through helm with the repository and version.
    let (st, out) = s
        .req(
            &dev,
            reqwest::Method::GET,
            &format!("/api/templates/helm/values?repo={repo}&chart=demo&version=0.1.0"),
            None,
        )
        .await;
    assert_eq!(st, 200, "{out}");
    assert_eq!(out.trim(), format!("show values demo --repo {repo} --version 0.1.0"));
    let bad = format!("/api/templates/helm/values?repo={repo}&chart=--kubeconfig");
    assert_eq!(s.req(&dev, reqwest::Method::GET, &bad, None).await.0, 400);
    let bad = format!("/api/templates/helm/install?repo={repo}&chart=demo");
    assert_eq!(s.req(&dev, reqwest::Method::GET, &bad, None).await.0, 400);

    // Someone else's repositories are theirs.
    let (st, _) = s.json(&dev, reqwest::Method::GET, "/api/users/1/helm/repositories", None).await;
    assert_eq!(st, 403);
    let (st, _) = s.json(&dev, reqwest::Method::DELETE, &format!("{repos}/{}", added["Id"]), None).await;
    assert_eq!(st, 204);
    assert_eq!(s.req(&dev, reqwest::Method::GET, &q, None).await.0, 403);
}

fn sh(dir: &Path, cmd: &str, args: &[&str]) {
    let out = std::process::Command::new(cmd).args(args).current_dir(dir).output().unwrap();
    assert!(out.status.success(), "{cmd} {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

/// Needs `CRANE_TEST_KUBECONFIG` (throwaway cluster with a namespace `team-a`) and
/// `helm` on PATH. Installs a ConfigMap-only chart from a locally served repository.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs CRANE_TEST_KUBECONFIG pointing at a throwaway cluster and helm"]
async fn releases_with_the_users_rights() {
    if std::env::var_os("CRANE_TEST_KUBECONFIG").is_none() {
        eprintln!("CRANE_TEST_KUBECONFIG not set; skipping");
        return;
    }
    let kubeconfig =
        std::fs::read_to_string(std::env::var("CRANE_TEST_KUBECONFIG").expect("CRANE_TEST_KUBECONFIG")).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let chart = tmp.path().join("src/crane-demo");
    std::fs::create_dir_all(chart.join("templates")).unwrap();
    std::fs::write(chart.join("Chart.yaml"), "apiVersion: v2\nname: crane-demo\nversion: 0.1.0\n").unwrap();
    std::fs::write(chart.join("values.yaml"), "greeting: hello\n").unwrap();
    std::fs::write(
        chart.join("templates/cm.yaml"),
        "apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: {{ .Release.Name }}-cm\ndata:\n  greeting: {{ .Values.greeting | quote }}\n",
    )
    .unwrap();
    let served = tmp.path().join("served");
    std::fs::create_dir_all(&served).unwrap();
    sh(tmp.path(), "helm", &["package", chart.to_str().unwrap(), "-d", served.to_str().unwrap()]);
    let base = serve(served.clone()).await;
    sh(&served, "helm", &["repo", "index", ".", "--url", &base]);

    let pw = admin_args(tmp.path());
    let (s, _) = Srv::start(&["--admin-password-file", pw.to_str().unwrap(), "--helm-repository", &base]).await;
    let admin = s.login("admin", "admin-password-123").await;
    let (_, env) = s
        .json(
            &admin,
            reqwest::Method::POST,
            "/api/crane/environments",
            Some(json!({"name": "k3s", "kind": "kubernetes_kubeconfig", "url": "", "kubeconfig": kubeconfig})),
        )
        .await;
    let env_id = env["id"].as_i64().unwrap();
    let (_, u) = s
        .json(
            &admin,
            reqwest::Method::POST,
            "/api/users",
            Some(json!({"Username": "dev", "Password": "dev-password-123", "Role": 2})),
        )
        .await;
    let uid = u["Id"].as_i64().unwrap();
    s.json(&admin, reqwest::Method::POST, "/api/crane/role-bindings", Some(json!({"subject": {"kind": "user", "id": uid}, "scope": {"kind": "environment", "id": env_id}, "role": "standard_user"}))).await;
    s.req(
        &admin,
        reqwest::Method::PUT,
        &format!("/api/crane/environments/{env_id}/namespaces/team-a/access"),
        Some(json!({"users": [uid], "teams": []})),
    )
    .await;
    let dev = s.login("dev", "dev-password-123").await;
    let helm = format!("/api/endpoints/{env_id}/kubernetes/helm");
    let install = |ns: &str, values: &str| json!({"Name": "demo", "Repo": base, "Chart": "crane-demo", "Namespace": ns, "Values": values});

    // A namespace-restricted user installs into team-a, not into kube-system.
    let (st, out) = s.json(&dev, reqwest::Method::POST, &helm, Some(install("kube-system", ""))).await;
    assert_eq!(st, 403, "{out}");
    let (st, out) =
        s.json(&dev, reqwest::Method::POST, &format!("{helm}?dryRun=true"), Some(install("team-a", ""))).await;
    assert_eq!(st, 200, "{out}");
    let (st, out) = s.json(&dev, reqwest::Method::POST, &helm, Some(install("team-a", "greeting: hi\n"))).await;
    assert_eq!(st, 200, "{out}");
    assert_eq!(out["name"], "demo");
    let (st, out) = s.json(&dev, reqwest::Method::POST, &helm, Some(install("team-a", "greeting: bye\n"))).await;
    assert_eq!((st, out["version"].as_i64()), (200, Some(2)), "{out}");

    let (st, list) = s.json(&dev, reqwest::Method::GET, &helm, None).await;
    assert_eq!(st, 200, "{list}");
    assert!(list.as_array().unwrap().iter().any(|r| r["name"] == "demo" && r["namespace"] == "team-a"), "{list}");
    let rel = format!("{helm}/demo?namespace=team-a");
    let (_, r) = s.json(&dev, reqwest::Method::GET, &rel, None).await;
    assert_eq!(r["values"]["greeting"], "bye", "{r}");
    assert!(r["manifest"].as_str().unwrap().contains("demo-cm"));
    let (_, h) = s.json(&dev, reqwest::Method::GET, &format!("{helm}/demo/history?namespace=team-a"), None).await;
    assert_eq!(h.as_array().unwrap().len(), 2, "{h}");
    let (st, r) =
        s.json(&dev, reqwest::Method::POST, &format!("{helm}/demo/rollback?namespace=team-a&revision=1"), None).await;
    assert_eq!(st, 200, "{r}");
    let (_, r) = s.json(&dev, reqwest::Method::GET, &rel, None).await;
    assert_eq!(r["values"]["greeting"], "hi", "rolled back: {r}");

    // Kubernetes itself enforces the user's limits too.
    let (st, out) = s.json(&dev, reqwest::Method::GET, &format!("{helm}?namespace=kube-system"), None).await;
    assert_eq!(st, 403, "{out}");
    let (st, _) = s.req(&dev, reqwest::Method::DELETE, &rel, None).await;
    assert_eq!(st, 204);
    let (_, list) = s.json(&admin, reqwest::Method::GET, &format!("{helm}?namespace=team-a"), None).await;
    assert!(!list.as_array().unwrap().iter().any(|r| r["name"] == "demo"), "{list}");
}
