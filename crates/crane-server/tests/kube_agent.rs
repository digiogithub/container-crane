//! Kubernetes environment reached through a real standard agent (contract test, local
//! throwaway cluster only). Covers platform detection and certificate pinning on
//! creation, the raw API proxy, the compatible helpers, snapshots, manifest stacks and
//! pod exec over websocket, all through `<agent>/kubernetes`.
//!
//! Target: a k3s container on the local Docker daemon with the agent deployed the
//! documented way (namespace `portainer`, a ServiceAccount bound to `cluster-admin`, a
//! Deployment of the agent image and a NodePort Service on 9001), with the node port
//! published on 127.0.0.1:
//!
//! ```text
//! docker run -d --name k3s --privileged -p 127.0.0.1:16473:30779 rancher/k3s:<tag> server --disable=traefik
//! docker save <agent image> | docker exec -i k3s ctr images import -
//! docker save busybox:latest | docker exec -i k3s ctr images import -
//! kubectl apply -f <manifest: namespace, ServiceAccount, ClusterRoleBinding, Deployment, NodePort 30779>
//! # or, with the chart (node port 30778): helm install crane charts/container-crane -n crane-agent \
//! #   --create-namespace --set server.enabled=false --set agent.enabled=true [--set agent.secretName=s]
//! # with a shared secret, also export AGENT_SECRET for the test (the agent then accepts
//! # every run's new key; without it the agent pins the first key: restart it between runs)
//! CRANE_TEST_KUBE_AGENT=127.0.0.1:16473 cargo test -p crane-server --test kube_agent -- --ignored
//! ```
//!
//! The exec part runs `sh` in a pod of `CRANE_TEST_KUBE_AGENT_IMAGE` (default
//! `busybox:latest`, pull policy `IfNotPresent`, so import it first). Everything the test
//! creates lives in the namespace `crane-kagent-test`, deleted at the end.

use std::time::Duration;

use clap::Parser;
use crane_server::config::Config;
use crane_server::state::AppState;
use futures_util::{SinkExt, StreamExt};
use reqwest::Method as M;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

const NS: &str = "crane-kagent-test";

struct Srv {
    base: String,
    http: reqwest::Client,
    auth: String,
}

impl Srv {
    async fn req(&self, method: M, path: &str, body: Option<Value>) -> (u16, Value) {
        let mut b =
            self.http.request(method, format!("http://{}{path}", self.base)).header("Authorization", &self.auth);
        if let Some(v) = body {
            b = b.json(&v);
        }
        let res = b.send().await.unwrap();
        let st = res.status().as_u16();
        (st, res.json().await.unwrap_or(Value::Null))
    }
}

#[tokio::test]
#[ignore = "needs CRANE_TEST_KUBE_AGENT (agent on a throwaway local cluster)"]
async fn kubernetes_through_a_real_agent() {
    let Ok(agent) = std::env::var("CRANE_TEST_KUBE_AGENT") else {
        eprintln!("CRANE_TEST_KUBE_AGENT not set; skipping");
        return;
    };
    let image = std::env::var("CRANE_TEST_KUBE_AGENT_IMAGE").unwrap_or_else(|_| "busybox:latest".into());
    let dir = tempfile::tempdir().unwrap();
    let pw = dir.path().join("pw");
    std::fs::write(&pw, "admin-password-123").unwrap();
    let config = Config::parse_from([
        "container-crane",
        "--data",
        dir.path().join("data").to_str().unwrap(),
        "--admin-password-file",
        pw.to_str().unwrap(),
    ]);
    let state = AppState::open(config).await.unwrap();
    let app = crane_server::api::router(state.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("127.0.0.1:{}", l.local_addr().unwrap().port());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    let http = reqwest::Client::new();
    let jwt: Value = http
        .post(format!("http://{base}/api/auth"))
        .json(&json!({"Username": "admin", "Password": "admin-password-123"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let s = Srv { base: base.clone(), http, auth: format!("Bearer {}", jwt["jwt"].as_str().unwrap()) };

    // Compatible creation (multipart, EndpointCreationType 2): detected as Kubernetes.
    let url = agent.trim_start_matches("tcp://").trim_start_matches("https://");
    let boundary = "crane-kagent-boundary";
    let mut form = String::new();
    for (k, v) in [("Name", "k3s-agent"), ("EndpointCreationType", "2"), ("URL", url)] {
        form.push_str(&format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n"));
    }
    form.push_str(&format!("--{boundary}--\r\n"));
    let res = s
        .http
        .post(format!("http://{base}/api/endpoints"))
        .header("Authorization", &s.auth)
        .header("content-type", format!("multipart/form-data; boundary={boundary}"))
        .body(form)
        .send()
        .await
        .unwrap();
    let st = res.status();
    let endpoint: Value = res.json().await.unwrap();
    assert!(st.is_success(), "{endpoint}");
    assert_eq!(endpoint["Type"], 6, "{endpoint}");
    let id = endpoint["Id"].as_i64().unwrap();
    let cfg = state.store().environment_config(id).await.unwrap();
    assert_eq!(cfg["agent_cert_sha256"].as_str().map(str::len), Some(64));
    assert!(cfg["agent_version"].as_str().is_some(), "{cfg}");
    let raw = |p: &str| format!("/api/endpoints/{id}/kubernetes{p}");
    let k = |p: &str| format!("/api/kubernetes/{id}{p}");

    // Raw proxy and compatible helpers.
    let (st, v) = s.req(M::GET, &raw("/api/v1/namespaces"), None).await;
    assert_eq!(st, 200, "{v}");
    assert!(v["items"].as_array().unwrap().iter().any(|n| n["metadata"]["name"] == "kube-system"), "{v}");
    let (st, v) = s.req(M::GET, &k("/version"), None).await;
    assert_eq!(st, 200, "{v}");
    assert!(v["gitVersion"].as_str().unwrap().starts_with('v'), "{v}");
    let (st, v) = s.req(M::POST, &k("/namespaces"), Some(json!({"Name": NS}))).await;
    assert_eq!(st, 200, "{v}");
    let (st, snap) = s.req(M::POST, &format!("/api/endpoints/{id}/snapshot"), None).await;
    assert!((200..300).contains(&st), "{snap}");
    let (_, e) = s.req(M::GET, &format!("/api/endpoints/{id}"), None).await;
    assert_eq!(e["Status"], 1, "{e}");

    // Manifest stack.
    let manifest = "apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: settings\ndata:\n  a: \"1\"\n";
    let (st, created) = s
        .req(
            M::POST,
            &format!("/api/stacks/create/kubernetes/string?endpointId={id}"),
            Some(json!({"StackName": "via-agent", "Namespace": NS, "StackFileContent": manifest})),
        )
        .await;
    assert_eq!(st, 200, "{created}");
    let sid = created["Id"].as_i64().unwrap();
    let (st, cm) = s.req(M::GET, &raw(&format!("/api/v1/namespaces/{NS}/configmaps/settings")), None).await;
    assert_eq!(st, 200, "{cm}");
    assert_eq!(cm["data"]["a"], "1");
    let (st, _) = s.req(M::DELETE, &format!("/api/stacks/{sid}?endpointId={id}"), None).await;
    assert!((200..300).contains(&st));

    // Pod exec over websocket (Kubernetes exec upgrade through the agent).
    let pod = json!({
        "apiVersion": "v1", "kind": "Pod",
        "metadata": {"name": "shell", "labels": {"crane.test": "1"}},
        "spec": {"terminationGracePeriodSeconds": 0, "containers": [{
            "name": "shell", "image": image, "imagePullPolicy": "IfNotPresent", "command": ["sleep", "600"]
        }]}
    });
    let (st, v) = s.req(M::POST, &raw(&format!("/api/v1/namespaces/{NS}/pods")), Some(pod)).await;
    assert_eq!(st, 201, "{v}");
    let mut phase = Value::Null;
    for _ in 0..120 {
        phase = s.req(M::GET, &raw(&format!("/api/v1/namespaces/{NS}/pods/shell")), None).await.1["status"]["phase"]
            .clone();
        if phase == "Running" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert_eq!(phase, "Running");
    let mut req = format!("ws://{base}/api/websocket/pod?endpointId={id}&namespace={NS}&podName=shell&command=sh")
        .into_client_request()
        .unwrap();
    req.headers_mut().insert("Authorization", s.auth.parse().unwrap());
    let (mut ws, _) = tokio_tungstenite::connect_async(req).await.expect("websocket upgrade");
    ws.send(Message::Text(r#"{"type":"resize","cols":100,"rows":30}"#.into())).await.unwrap();
    ws.send(Message::Text("echo crane-$((40+2)); stty size\n".into())).await.unwrap();
    let mut out = String::new();
    let ok = tokio::time::timeout(Duration::from_secs(20), async {
        while let Some(Ok(m)) = ws.next().await {
            if let Message::Binary(b) = m {
                out.push_str(&String::from_utf8_lossy(&b));
                if out.contains("crane-42") && out.contains("30 100") {
                    return true;
                }
            }
        }
        false
    })
    .await
    .unwrap_or(false);
    let _ = ws.send(Message::Text("exit\n".into())).await;

    // Clean up before asserting on the exec output.
    let (st, _) = s.req(M::DELETE, &raw(&format!("/api/v1/namespaces/{NS}")), None).await;
    assert_eq!(st, 200);
    assert!(ok, "exec output was: {out:?}");

    // Helm needs direct API access, which agents do not give.
    let (st, _) = s.req(M::GET, &format!("/api/endpoints/{id}/kubernetes/helm"), None).await;
    assert_ne!(st, 200);
}
