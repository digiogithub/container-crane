//! Kubernetes manifest stacks against a throwaway cluster (k3s in Docker, k3d, kind).
//! Needs `CRANE_TEST_KUBECONFIG`; creates and removes namespace-scoped objects in
//! `crane-stack-test` (created by the test, deleted at the end).

use clap::Parser;
use crane_server::config::Config;
use crane_server::state::AppState;
use serde_json::{Value, json};

struct Srv {
    base: String,
    auth: String,
    http: reqwest::Client,
}

impl Srv {
    async fn req(&self, m: reqwest::Method, path: &str, body: Option<Value>) -> (u16, Value) {
        let mut r = self.http.request(m, format!("{}{path}", self.base)).header("Authorization", &self.auth);
        if let Some(b) = body {
            r = r.json(&b);
        }
        let res = r.send().await.unwrap();
        let s = res.status().as_u16();
        (s, res.json().await.unwrap_or(Value::Null))
    }
}

#[tokio::test]
#[ignore = "needs CRANE_TEST_KUBECONFIG pointing at a throwaway cluster"]
async fn manifest_stack_lifecycle() {
    if std::env::var_os("CRANE_TEST_KUBECONFIG").is_none() {
        eprintln!("CRANE_TEST_KUBECONFIG not set; skipping");
        return;
    }
    let kubeconfig =
        std::fs::read_to_string(std::env::var("CRANE_TEST_KUBECONFIG").expect("CRANE_TEST_KUBECONFIG")).unwrap();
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
        AppState::from_parts(config, store, crane_store::crypto::SecretBox::new(&[6u8; 32]).unwrap()).await.unwrap();
    let app = crane_server::api::router(state);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    let http = reqwest::Client::new();
    let jwt: Value = http
        .post(format!("{base}/api/auth"))
        .json(&json!({"Username": "admin", "Password": "admin-password-123"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let s = Srv { base, auth: format!("Bearer {}", jwt["jwt"].as_str().unwrap()), http };
    let (_, env) = s
        .req(
            reqwest::Method::POST,
            "/api/crane/environments",
            Some(json!({"name": "k", "kind": "kubernetes_kubeconfig", "url": "", "kubeconfig": kubeconfig})),
        )
        .await;
    let id = env["id"].as_i64().unwrap();
    let k = |p: &str| format!("/api/endpoints/{id}/kubernetes{p}");
    let ns = "crane-stack-test";
    s.req(
        reqwest::Method::POST,
        &k("/api/v1/namespaces"),
        Some(json!({"apiVersion": "v1", "kind": "Namespace", "metadata": {"name": ns}})),
    )
    .await;

    let manifest = "apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: settings\ndata:\n  a: \"1\"\n---\napiVersion: v1\nkind: Secret\nmetadata:\n  name: creds\nstringData:\n  token: t\n";
    let (st, created) = s
        .req(
            reqwest::Method::POST,
            &format!("/api/stacks/create/kubernetes/string?endpointId={id}"),
            Some(json!({"StackName": "demo", "Namespace": ns, "StackFileContent": manifest})),
        )
        .await;
    assert_eq!(st, 200, "{created}");
    assert_eq!(
        (created["Type"].as_i64(), created["Status"].as_i64(), created["Namespace"].as_str()),
        (Some(3), Some(1), Some(ns))
    );
    let sid = created["Id"].as_i64().unwrap();
    let (st, cm) = s.req(reqwest::Method::GET, &k(&format!("/api/v1/namespaces/{ns}/configmaps/settings")), None).await;
    assert_eq!(st, 200);
    assert_eq!(cm["metadata"]["labels"]["crane.dev/stack"], "demo");

    // A broken manifest is refused without creating a stack.
    let (st, _) = s
        .req(
            reqwest::Method::POST,
            &format!("/api/stacks/create/kubernetes/string?endpointId={id}"),
            Some(json!({"StackName": "bad", "Namespace": ns, "StackFileContent": "apiVersion: nope/v1\nkind: Nothing\nmetadata: {name: x}\n"})),
        )
        .await;
    assert_eq!(st, 400);

    // Update with prune: the Secret is removed, the ConfigMap changes.
    let updated = "apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: settings\ndata:\n  a: \"2\"\n";
    let (st, _) = s
        .req(
            reqwest::Method::PUT,
            &format!("/api/stacks/{sid}?endpointId={id}"),
            Some(json!({"StackFileContent": updated, "Prune": true})),
        )
        .await;
    assert_eq!(st, 200);
    let (_, cm) = s.req(reqwest::Method::GET, &k(&format!("/api/v1/namespaces/{ns}/configmaps/settings")), None).await;
    assert_eq!(cm["data"]["a"], "2");
    assert_eq!(s.req(reqwest::Method::GET, &k(&format!("/api/v1/namespaces/{ns}/secrets/creds")), None).await.0, 404);
    assert_eq!(s.req(reqwest::Method::POST, &format!("/api/stacks/{sid}/stop?endpointId={id}"), None).await.0, 400);

    let (st, _) = s.req(reqwest::Method::DELETE, &format!("/api/stacks/{sid}?endpointId={id}"), None).await;
    assert_eq!(st, 204);
    assert_eq!(
        s.req(reqwest::Method::GET, &k(&format!("/api/v1/namespaces/{ns}/configmaps/settings")), None).await.0,
        404
    );
    s.req(reqwest::Method::DELETE, &k(&format!("/api/v1/namespaces/{ns}")), None).await;
}
