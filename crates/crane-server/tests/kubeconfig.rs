//! Kubeconfig download used with the real kubectl against a throwaway cluster:
//! `CRANE_TEST_KUBECONFIG=... cargo test -p crane-server --test kubeconfig -- --ignored`
//! (needs `kubectl` on PATH; reads namespaces `team-a` and `kube-system`).

use clap::Parser;
use crane_server::config::Config;
use crane_server::state::AppState;
use serde_json::{Value, json};

async fn post(http: &reqwest::Client, base: &str, auth: &str, path: &str, body: Value) -> Value {
    let r = http.post(format!("{base}{path}")).header("Authorization", auth).json(&body).send().await.unwrap();
    r.json().await.unwrap_or(Value::Null)
}

fn kubectl(cfg: &std::path::Path, args: &[&str]) -> (bool, String) {
    let out = std::process::Command::new("kubectl")
        .arg("--kubeconfig")
        .arg(cfg)
        .args(args)
        .env_remove("KUBECONFIG")
        .output()
        .unwrap();
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs CRANE_TEST_KUBECONFIG and kubectl"]
async fn kubectl_through_the_proxy_with_user_rights() {
    if std::env::var_os("CRANE_TEST_KUBECONFIG").is_none() {
        eprintln!("CRANE_TEST_KUBECONFIG not set; skipping");
        return;
    }
    let cluster =
        std::fs::read_to_string(std::env::var("CRANE_TEST_KUBECONFIG").expect("CRANE_TEST_KUBECONFIG")).unwrap();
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
    let store = crane_store::Store::in_memory().await.unwrap();
    let state =
        AppState::from_parts(config, store, crane_store::crypto::SecretBox::new(&[8u8; 32]).unwrap()).await.unwrap();
    let app = crane_server::api::router(state);
    // Plain HTTP refuses (kubectl would drop the token); HTTPS like the 9443 listener.
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let plain = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    let plain_app = app.clone();
    tokio::spawn(async move { axum::serve(l, plain_app).await.unwrap() });
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let cert = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    let tls = axum_server::tls_rustls::RustlsConfig::from_pem(
        cert.cert.pem().into_bytes(),
        cert.signing_key.serialize_pem().into_bytes(),
    )
    .await
    .unwrap();
    let sl = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    sl.set_nonblocking(true).unwrap();
    let base = format!("https://127.0.0.1:{}", sl.local_addr().unwrap().port());
    let server = axum_server::from_tcp_rustls(sl, tls).unwrap();
    let tls_app = app.layer(axum::Extension(crane_server::tls::OverTls));
    tokio::spawn(async move { server.serve(tls_app.into_make_service()).await });
    let http = reqwest::Client::builder().danger_accept_invalid_certs(true).build().unwrap();
    let jwt = post(&http, &base, "", "/api/auth", json!({"Username": "admin", "Password": "admin-password-123"})).await;
    let admin = format!("Bearer {}", jwt["jwt"].as_str().unwrap());
    let env = post(
        &http,
        &base,
        &admin,
        "/api/crane/environments",
        json!({"name": "k3s", "kind": "kubernetes_kubeconfig", "url": "", "kubeconfig": cluster}),
    )
    .await;
    let env_id = env["id"].as_i64().unwrap();
    let u =
        post(&http, &base, &admin, "/api/users", json!({"Username": "dev", "Password": "dev-password-123", "Role": 2}))
            .await;
    let uid = u["Id"].as_i64().unwrap();
    post(&http, &base, &admin, "/api/crane/role-bindings", json!({"subject": {"kind": "user", "id": uid}, "scope": {"kind": "environment", "id": env_id}, "role": "read_only_user"})).await;
    http.put(format!("{base}/api/crane/environments/{env_id}/namespaces/team-a/access"))
        .header("Authorization", &admin)
        .json(&json!({"users": [uid], "teams": []}))
        .send()
        .await
        .unwrap();

    // The user downloads a kubeconfig with an API key (kubectl sends it as a bearer).
    let jwt = post(&http, &base, "", "/api/auth", json!({"Username": "dev", "Password": "dev-password-123"})).await;
    let dev = format!("Bearer {}", jwt["jwt"].as_str().unwrap());
    let key = post(
        &http,
        &base,
        &dev,
        &format!("/api/users/{uid}/tokens"),
        json!({"description": "kubectl", "password": "dev-password-123"}),
    )
    .await;
    let raw = key["rawAPIKey"].as_str().unwrap();
    let res = http.get(format!("{plain}/api/kubernetes/config")).header("X-API-Key", raw).send().await.unwrap();
    assert_eq!(res.status().as_u16(), 400);
    let res =
        http.get(format!("{base}/api/kubernetes/config?ids[]={env_id}")).header("X-API-Key", raw).send().await.unwrap();
    let status = res.status().as_u16();
    assert_eq!(status, 200, "{}", res.text().await.unwrap());
    let yaml = res.text().await.unwrap();
    assert!(yaml.contains(raw) && yaml.contains(&format!("/api/endpoints/{env_id}/kubernetes")), "{yaml}");
    let cfg = dir.path().join("kubeconfig.yaml");
    std::fs::write(&cfg, &yaml).unwrap();

    let (ok, out) = kubectl(&cfg, &["get", "pods", "-n", "team-a", "-o", "name"]);
    assert!(ok && out.contains("pod/shell"), "{out}");
    let (ok, out) = kubectl(&cfg, &["get", "pods", "-n", "kube-system"]);
    assert!(!ok && out.to_lowercase().contains("forbidden"), "{out}");
    let (ok, out) = kubectl(&cfg, &["get", "pods", "-A", "-o", "name"]);
    assert!(ok && out.contains("pod/shell") && !out.contains("coredns"), "{out}");
    let (ok, out) = kubectl(&cfg, &["delete", "pod", "shell", "-n", "team-a", "--dry-run=server"]);
    assert!(!ok, "read-only user deleted a pod: {out}");
}
