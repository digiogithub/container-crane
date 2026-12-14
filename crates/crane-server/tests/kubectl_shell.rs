//! Web kubectl shell against a throwaway cluster (k3s in Docker, k3d, kind).
//! Needs `CRANE_TEST_KUBECONFIG`, a namespace `team-a` with a pod `shell`
//! (`kubectl create ns team-a && kubectl -n team-a run shell --image=alpine -- sleep 3600`)
//! and network access to pull the shell image. Creates and removes objects in the
//! `crane-shell` namespace plus `crane-user-*` bindings.

use std::time::Duration;

use clap::Parser;
use crane_server::config::Config;
use crane_server::state::AppState;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

async fn post(http: &reqwest::Client, base: &str, auth: &str, path: &str, body: Value) -> Value {
    let r = http.post(format!("http://{base}{path}")).header("Authorization", auth).json(&body).send().await.unwrap();
    r.json().await.unwrap_or(Value::Null)
}

/// Runs `script` in a kubectl shell and returns the output once `done` appears.
async fn shell(base: &str, auth: &str, env: i64, script: &str, done: &str) -> String {
    let mut req = format!("ws://{base}/api/websocket/kubernetes-shell?endpointId={env}").into_client_request().unwrap();
    req.headers_mut().insert("Authorization", auth.parse().unwrap());
    let (mut ws, _) = tokio_tungstenite::connect_async(req).await.expect("websocket upgrade");
    ws.send(Message::Text(format!("{script}; echo {done}-$((1+1))\n").into())).await.unwrap();
    let marker = format!("{done}-2");
    let mut out = String::new();
    let _ = tokio::time::timeout(Duration::from_secs(60), async {
        while let Some(Ok(m)) = ws.next().await {
            if let Message::Binary(b) = m {
                out.push_str(&String::from_utf8_lossy(&b));
                if out.contains(&marker) {
                    break;
                }
            }
        }
    })
    .await;
    // Close like a browser leaving the page (no `exit`): the pod must still go.
    let _ = ws.close(None).await;
    assert!(out.contains(&marker), "no end marker; output: {out:?}");
    out
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs CRANE_TEST_KUBECONFIG pointing at a throwaway cluster"]
async fn kubectl_shell_has_the_users_rights_only() {
    if std::env::var_os("CRANE_TEST_KUBECONFIG").is_none() {
        eprintln!("CRANE_TEST_KUBECONFIG not set; skipping");
        return;
    }
    let kubeconfig =
        std::fs::read_to_string(std::env::var("CRANE_TEST_KUBECONFIG").expect("CRANE_TEST_KUBECONFIG")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let pw = dir.path().join("pw");
    std::fs::write(&pw, "admin-password-123").unwrap();
    let config = Config::parse_from(["container-crane", "--admin-password-file", pw.to_str().unwrap()]);
    let store = crane_store::Store::in_memory().await.unwrap();
    let state =
        AppState::from_parts(config, store, crane_store::crypto::SecretBox::new(&[5u8; 32]).unwrap()).await.unwrap();
    let client = crane_kube::cluster::from_kubeconfig(&kubeconfig).await.unwrap();
    use k8s_openapi::api::core::v1::Pod;
    let pods: kube::Api<Pod> = kube::Api::namespaced(client.clone(), "crane-shell");
    let before: Vec<Option<String>> = pods
        .list(&Default::default())
        .await
        .map(|l| l.items.into_iter().map(|p| p.metadata.name).collect())
        .unwrap_or_default();
    let app = crane_server::api::router(state);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("127.0.0.1:{}", l.local_addr().unwrap().port());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    let http = reqwest::Client::new();
    let jwt = post(&http, &base, "", "/api/auth", json!({"Username": "admin", "Password": "admin-password-123"})).await;
    let admin = format!("Bearer {}", jwt["jwt"].as_str().unwrap());
    let env = post(
        &http,
        &base,
        &admin,
        "/api/crane/environments",
        json!({"name": "k3s", "kind": "kubernetes_kubeconfig", "url": "", "kubeconfig": kubeconfig}),
    )
    .await;
    let env_id = env["id"].as_i64().unwrap();
    let u =
        post(&http, &base, &admin, "/api/users", json!({"Username": "dev", "Password": "dev-password-123", "Role": 2}))
            .await;
    let uid = u["Id"].as_i64().unwrap();
    let binding = post(&http, &base, &admin, "/api/crane/role-bindings", json!({"subject": {"kind": "user", "id": uid}, "scope": {"kind": "environment", "id": env_id}, "role": "read_only_user"})).await;
    http.put(format!("http://{base}/api/crane/environments/{env_id}/namespaces/team-a/access"))
        .header("Authorization", &admin)
        .json(&json!({"users": [uid], "teams": []}))
        .send()
        .await
        .unwrap();
    let jwt = post(&http, &base, "", "/api/auth", json!({"Username": "dev", "Password": "dev-password-123"})).await;
    let dev = format!("Bearer {}", jwt["jwt"].as_str().unwrap());

    // Read-only, namespace team-a: sees its pod, nothing else, cannot change anything.
    let out = shell(
        &base,
        &dev,
        env_id,
        "id -u; kubectl get pods -o name; kubectl get pods -n kube-system 2>&1 | tail -1; kubectl delete pod shell --dry-run=server 2>&1 | tail -1; kubectl auth can-i get secrets",
        "ro",
    )
    .await;
    assert!(out.contains("65532"), "{out}");
    assert!(out.contains("pod/shell"), "default namespace should be team-a: {out}");
    assert!(out.matches("forbidden").count() >= 2, "{out}");
    assert!(out.contains("\nno") || out.contains("no\r"), "read-only can read secrets: {out}");

    // The admin gets cluster-admin; the earlier namespaced bindings of `dev` stay
    // separate (another ServiceAccount).
    let out = shell(&base, &admin, env_id, "kubectl auth can-i '*' '*' --all-namespaces", "adm").await;
    assert!(out.contains("yes"), "{out}");

    // Losing access removes the bindings on the next session and refuses it.
    http.delete(format!("http://{base}/api/crane/role-bindings/{}", binding["id"]))
        .header("Authorization", &admin)
        .send()
        .await
        .unwrap();
    let mut req =
        format!("ws://{base}/api/websocket/kubernetes-shell?endpointId={env_id}").into_client_request().unwrap();
    req.headers_mut().insert("Authorization", dev.parse().unwrap());
    assert!(tokio_tungstenite::connect_async(req).await.is_err(), "user without access got a shell");
    use k8s_openapi::api::rbac::v1::RoleBinding;
    let rbs: kube::Api<RoleBinding> = kube::Api::all(client.clone());
    let lp = kube::api::ListParams::default().labels(&format!("crane.dev/shell-user={uid}"));
    assert!(rbs.list(&lp).await.unwrap().items.is_empty(), "bindings of a user without access remain");

    // Pods are deleted when sessions end (pods of other servers on the cluster are
    // ignored).
    let mut left = usize::MAX;
    for _ in 0..30 {
        left = pods
            .list(&Default::default())
            .await
            .unwrap()
            .items
            .iter()
            .filter(|p| p.metadata.deletion_timestamp.is_none() && !before.contains(&p.metadata.name))
            .count();
        if left == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert_eq!(left, 0, "shell pods left behind");
}
