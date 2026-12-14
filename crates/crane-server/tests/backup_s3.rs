//! Backups to S3 against an in-process mock S3 server (path-style, ListObjectsV2,
//! PUT/GET/DELETE) that verifies every request's SigV4 signature with its own
//! implementation.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use axum::body::{Body, Bytes};
use axum::http::{HeaderMap, Method, Request, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use clap::Parser;
use crane_server::config::Config;
use crane_server::state::AppState;
use hmac::{Hmac, KeyInit, Mac};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tower::ServiceExt;

const BUCKET: &str = "backups";
const ACCESS_KEY: &str = "AKIACRANETEST";
const SECRET_KEY: &str = "s3-secret-value-never-shown";
const REGION: &str = "eu-test-1";

// --- mock S3 -----------------------------------------------------------------------

#[derive(Default)]
struct Mock {
    objects: BTreeMap<String, Vec<u8>>,
    requests: usize,
    bad_signatures: usize,
    /// Last request headers (to check nothing secret travels in clear).
    seen_headers: Vec<String>,
}

type Shared = Arc<Mutex<Mock>>;

fn hmac(key: &[u8], data: &str) -> Vec<u8> {
    let mut m = <Hmac<Sha256> as KeyInit>::new_from_slice(key).unwrap();
    m.update(data.as_bytes());
    m.finalize().into_bytes().to_vec()
}

fn hex_sha(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

/// Independent SigV4 encoding (RFC 3986 unreserved set).
fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            out.push(u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap(), 16).unwrap());
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

fn query_pairs(uri: &Uri) -> Vec<(String, String)> {
    uri.query()
        .unwrap_or("")
        .split('&')
        .filter(|s| !s.is_empty())
        .map(|kv| {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            (pct_decode(k), pct_decode(v))
        })
        .collect()
}

/// Recomputes the signature of a received request; `Err` explains the mismatch.
fn verify(method: &Method, uri: &Uri, headers: &HeaderMap, body: &[u8]) -> Result<(), String> {
    let auth = headers.get("authorization").and_then(|v| v.to_str().ok()).ok_or("no Authorization")?;
    let rest = auth.strip_prefix("AWS4-HMAC-SHA256 ").ok_or("not SigV4")?;
    let mut cred = "";
    let mut signed = "";
    let mut sig = "";
    for part in rest.split(", ") {
        if let Some(v) = part.strip_prefix("Credential=") {
            cred = v;
        } else if let Some(v) = part.strip_prefix("SignedHeaders=") {
            signed = v;
        } else if let Some(v) = part.strip_prefix("Signature=") {
            sig = v;
        }
    }
    let scope: Vec<&str> = cred.split('/').collect();
    if scope.len() != 5
        || scope[0] != ACCESS_KEY
        || scope[2] != REGION
        || scope[3] != "s3"
        || scope[4] != "aws4_request"
    {
        return Err(format!("bad credential scope {cred}"));
    }
    let payload = headers.get("x-amz-content-sha256").and_then(|v| v.to_str().ok()).ok_or("no x-amz-content-sha256")?;
    if payload != hex_sha(body) {
        return Err("x-amz-content-sha256 does not match the body".into());
    }
    let date = headers.get("x-amz-date").and_then(|v| v.to_str().ok()).ok_or("no x-amz-date")?;
    if !date.starts_with(scope[1]) {
        return Err("date and scope differ".into());
    }
    for required in ["host", "x-amz-content-sha256", "x-amz-date"] {
        if !signed.split(';').any(|h| h == required) {
            return Err(format!("{required} is not signed"));
        }
    }
    let mut canon_headers = String::new();
    for h in signed.split(';') {
        let v = headers.get(h).and_then(|v| v.to_str().ok()).ok_or(format!("signed header {h} missing"))?;
        canon_headers.push_str(&format!("{h}:{}\n", v.trim()));
    }
    let mut q: Vec<(String, String)> = query_pairs(uri).into_iter().map(|(k, v)| (enc(&k), enc(&v))).collect();
    q.sort();
    let q = q.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&");
    let path = uri.path().split('/').map(|seg| enc(&pct_decode(seg))).collect::<Vec<_>>().join("/");
    let creq = format!("{method}\n{path}\n{q}\n{canon_headers}\n{signed}\n{payload}");
    let sts = format!("AWS4-HMAC-SHA256\n{date}\n{}/{REGION}/s3/aws4_request\n{}", scope[1], hex_sha(creq.as_bytes()));
    let mut k = hmac(format!("AWS4{SECRET_KEY}").as_bytes(), scope[1]);
    for part in [REGION, "s3", "aws4_request"] {
        k = hmac(&k, part);
    }
    let expected: String = hmac(&k, &sts).iter().map(|b| format!("{b:02x}")).collect();
    if expected != sig { Err("SignatureDoesNotMatch".into()) } else { Ok(()) }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn s3_error(status: StatusCode, code: &str) -> Response {
    (status, format!("<Error><Code>{code}</Code><Message>{code}</Message></Error>")).into_response()
}

async fn mock_handler(axum::extract::State(m): axum::extract::State<Shared>, req: Request<Body>) -> Response {
    let (parts, body) = req.into_parts();
    let body = axum::body::to_bytes(body, usize::MAX).await.unwrap_or_else(|_| Bytes::new());
    let mut mock = m.lock().unwrap();
    mock.requests += 1;
    mock.seen_headers = parts.headers.iter().map(|(k, v)| format!("{k}: {}", v.to_str().unwrap_or(""))).collect();
    if let Err(e) = verify(&parts.method, &parts.uri, &parts.headers, &body) {
        mock.bad_signatures += 1;
        return s3_error(
            StatusCode::FORBIDDEN,
            if e == "SignatureDoesNotMatch" { "SignatureDoesNotMatch" } else { "AccessDenied" },
        );
    }
    let path = pct_decode(parts.uri.path());
    let Some(rest) = path.strip_prefix(&format!("/{BUCKET}")) else {
        return s3_error(StatusCode::NOT_FOUND, "NoSuchBucket");
    };
    if rest.is_empty() || rest == "/" {
        if parts.method != Method::GET {
            return s3_error(StatusCode::METHOD_NOT_ALLOWED, "MethodNotAllowed");
        }
        let q: BTreeMap<String, String> = query_pairs(&parts.uri).into_iter().collect();
        assert_eq!(q.get("list-type").map(String::as_str), Some("2"));
        let prefix = q.get("prefix").cloned().unwrap_or_default();
        let after = q.get("continuation-token").cloned().unwrap_or_default();
        // Pages of two keys, to exercise continuation.
        let keys: Vec<(&String, &Vec<u8>)> =
            mock.objects.iter().filter(|(k, _)| k.starts_with(&prefix) && **k > after).take(3).collect();
        let truncated = keys.len() > 2;
        let page = &keys[..keys.len().min(2)];
        let mut xml = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><ListBucketResult><Name>{BUCKET}</Name><IsTruncated>{truncated}</IsTruncated>"
        );
        for (k, v) in page {
            xml.push_str(&format!(
                "<Contents><Key>{}</Key><LastModified>2026-01-01T00:00:00.000Z</LastModified><Size>{}</Size></Contents>",
                xml_escape(k),
                v.len()
            ));
        }
        if truncated {
            xml.push_str(&format!("<NextContinuationToken>{}</NextContinuationToken>", xml_escape(page[1].0)));
        }
        xml.push_str("</ListBucketResult>");
        return (StatusCode::OK, xml).into_response();
    }
    let key = rest.trim_start_matches('/').to_owned();
    match parts.method {
        Method::PUT => {
            mock.objects.insert(key, body.to_vec());
            StatusCode::OK.into_response()
        }
        Method::GET => match mock.objects.get(&key) {
            Some(v) => (StatusCode::OK, v.clone()).into_response(),
            None => s3_error(StatusCode::NOT_FOUND, "NoSuchKey"),
        },
        Method::DELETE => {
            mock.objects.remove(&key);
            StatusCode::NO_CONTENT.into_response()
        }
        _ => s3_error(StatusCode::METHOD_NOT_ALLOWED, "MethodNotAllowed"),
    }
}

async fn start_mock() -> (String, Shared) {
    let shared: Shared = Arc::default();
    let app = axum::Router::new().fallback(mock_handler).with_state(shared.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), shared)
}

// --- API helpers -------------------------------------------------------------------

fn config(data: &std::path::Path, setup_token: bool) -> Config {
    let mut args = vec!["container-crane".to_owned(), "--data".into(), data.display().to_string()];
    if !setup_token {
        args.push("--no-setup-token".into());
    }
    Config::parse_from(args)
}

async fn call(
    app: &axum::Router,
    method: &str,
    path: &str,
    auth: Option<&str>,
    extra: &[(&str, &str)],
    body: Option<Value>,
) -> (StatusCode, Value, String) {
    let mut b = Request::builder().method(method).uri(path).header("content-type", "application/json");
    if let Some(a) = auth {
        b = b.header("Authorization", format!("Bearer {a}"));
    }
    for (k, v) in extra {
        b = b.header(*k, *v);
    }
    let body = body.map(|v| Body::from(v.to_string())).unwrap_or_else(Body::empty);
    let res = app.clone().oneshot(b.body(body).unwrap()).await.unwrap();
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null), text)
}

async fn login(app: &axum::Router, user: &str, password: &str) -> String {
    let (s, v, t) =
        call(app, "POST", "/api/auth", None, &[], Some(json!({"Username": user, "Password": password}))).await;
    assert_eq!(s, StatusCode::OK, "{t}");
    v["jwt"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn s3_backups_upload_prune_and_restore() {
    let (endpoint, mock) = start_mock().await;
    let tmp = tempfile::tempdir().unwrap();
    let (a_dir, b_dir) = (tmp.path().join("a"), tmp.path().join("b"));

    let a = AppState::open(config(&a_dir, false)).await.unwrap();
    let app = crane_server::api::router(a.clone());
    let creds = json!({"Username": "root", "Password": "a-very-long-password"});
    assert!(call(&app, "POST", "/api/users/admin/init", None, &[], Some(creds)).await.0.is_success());
    let admin = login(&app, "root", "a-very-long-password").await;
    let (s, _, t) = call(
        &app,
        "POST",
        "/api/users",
        Some(&admin),
        &[],
        Some(json!({"Username": "dev", "Password": "dev-password-123", "Role": 2})),
    )
    .await;
    assert!(s.is_success(), "{t}");
    let dev = login(&app, "dev", "dev-password-123").await;

    // Non-administrators get nothing.
    for (m, p) in [
        ("GET", "/api/backup/s3/settings"),
        ("PUT", "/api/backup/s3/settings"),
        ("POST", "/api/backup/s3/execute"),
        ("GET", "/api/backup/s3/status"),
        ("GET", "/api/backup/s3/backups"),
        ("POST", "/api/backup/s3/restore"),
    ] {
        let body = (m != "GET").then(|| json!({"key": "x", "enabled": false}));
        assert_eq!(call(&app, m, p, Some(&dev), &[], body).await.0, StatusCode::FORBIDDEN, "{m} {p}");
    }

    // Validation: plain http to a remote host, bad cron, enabling without a secret.
    let bad = [
        json!({"s3CompatibleHost": "http://s3.example.com", "bucketName": BUCKET}),
        json!({"cronRule": "61 * * * *"}),
        json!({"enabled": true, "cronRule": "0 3 * * *", "bucketName": BUCKET, "accessKeyID": ACCESS_KEY}),
    ];
    for body in bad {
        let (s, _, t) = call(&app, "PUT", "/api/backup/s3/settings", Some(&admin), &[], Some(body)).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{t}");
    }

    let settings = json!({
        "enabled": true,
        "cronRule": "0 3 * * *",
        "s3CompatibleHost": endpoint,
        "region": REGION,
        "bucketName": BUCKET,
        "prefix": "crane",
        "accessKeyID": ACCESS_KEY,
        "secretAccessKey": SECRET_KEY,
        "pathStyle": true,
        "password": "archive-pw",
        "keepLast": 2,
    });
    let (s, v, t) = call(&app, "PUT", "/api/backup/s3/settings", Some(&admin), &[], Some(settings)).await;
    assert_eq!(s, StatusCode::OK, "{t}");
    assert!(!t.contains(SECRET_KEY) && !t.contains("archive-pw"), "{t}");
    assert_eq!(v["prefix"], "crane/");
    assert!(v["nextRun"].as_i64().is_some());
    let (s, v, t) = call(&app, "GET", "/api/backup/s3/settings", Some(&admin), &[], None).await;
    assert_eq!(s, StatusCode::OK);
    assert!(!t.contains(SECRET_KEY) && !t.contains("archive-pw"), "{t}");
    assert_eq!(v["secretAccessKeySet"], true);
    assert_eq!(v["passwordSet"], true);
    assert_eq!(v["accessKeyID"], ACCESS_KEY);
    assert_eq!(v["keepLast"], 2);

    // Older archives, an unrelated object and another prefix.
    {
        let mut m = mock.lock().unwrap();
        for k in [
            "crane/crane-backup-2020-01-01_00-00-00.tar.gz",
            "crane/crane-backup-2020-01-02_00-00-00.tar.gz",
            "crane/crane-backup-2020-01-03_00-00-00.tar.gz",
            "crane/notes.txt",
            "other/crane-backup-2019-01-01_00-00-00.tar.gz",
        ] {
            m.objects.insert(k.into(), b"old".to_vec());
        }
    }

    // A missing bucket is reported as such, not as a missing archive.
    let (s, _, _) =
        call(&app, "PUT", "/api/backup/s3/settings", Some(&admin), &[], Some(json!({"bucketName": "nope"}))).await;
    assert_eq!(s, StatusCode::OK);
    let (s, _, t) = call(&app, "POST", "/api/backup/s3/execute", Some(&admin), &[], None).await;
    assert_eq!(s, StatusCode::BAD_GATEWAY, "{t}");
    assert!(t.contains("NoSuchBucket"), "{t}");
    let (s, _, _) =
        call(&app, "PUT", "/api/backup/s3/settings", Some(&admin), &[], Some(json!({"bucketName": BUCKET}))).await;
    assert_eq!(s, StatusCode::OK);

    let (s, v, t) = call(&app, "POST", "/api/backup/s3/execute", Some(&admin), &[], None).await;
    assert_eq!(s, StatusCode::OK, "{t}");
    let key = v["key"].as_str().unwrap().to_owned();
    assert!(key.starts_with("crane/crane-backup-") && key.ends_with(".tar.gz.enc"), "{key}");
    assert_eq!(v["Failed"], false);
    assert_eq!(v["pruned"], 2);
    {
        let m = mock.lock().unwrap();
        assert_eq!(m.bad_signatures, 0);
        let keys: Vec<&str> = m.objects.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            vec![
                "crane/crane-backup-2020-01-03_00-00-00.tar.gz",
                key.as_str(),
                "crane/notes.txt",
                "other/crane-backup-2019-01-01_00-00-00.tar.gz"
            ]
        );
        assert!(m.objects[&key].starts_with(b"CRANEBK1"), "sealed with the stored password");
        assert!(m.seen_headers.iter().all(|h| !h.contains(SECRET_KEY)));
    }

    let (s, v, _) = call(&app, "GET", "/api/backup/s3/status", Some(&admin), &[], None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["ok"], true);
    assert_eq!(v["key"], key.as_str());
    assert_eq!(v["trigger"], "manual");
    assert!(v["size"].as_u64().unwrap() > 100);
    assert!(v["TimestampUTC"].as_str().unwrap().ends_with('Z'));

    let (s, v, t) = call(&app, "GET", "/api/backup/s3/backups", Some(&admin), &[], None).await;
    assert_eq!(s, StatusCode::OK, "{t}");
    let listed: Vec<&str> = v.as_array().unwrap().iter().map(|o| o["key"].as_str().unwrap()).collect();
    assert_eq!(listed, vec![key.as_str(), "crane/crane-backup-2020-01-03_00-00-00.tar.gz"]);

    // A write without the secret keeps it; a wrong one fails visibly and is recorded.
    let (s, v, _) = call(&app, "PUT", "/api/backup/s3/settings", Some(&admin), &[], Some(json!({"keepLast": 0}))).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["secretAccessKeySet"], true);
    assert_eq!(v["keepLast"], 0);
    let (s, _, _) =
        call(&app, "PUT", "/api/backup/s3/settings", Some(&admin), &[], Some(json!({"secretAccessKey": "wrong"})))
            .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _, t) = call(&app, "POST", "/api/backup/s3/execute", Some(&admin), &[], None).await;
    assert_eq!(s, StatusCode::BAD_GATEWAY, "{t}");
    assert!(t.contains("SignatureDoesNotMatch"), "{t}");
    let (_, v, _) = call(&app, "GET", "/api/backup/s3/status", Some(&admin), &[], None).await;
    assert_eq!(v["Failed"], true);
    assert!(v["error"].as_str().unwrap().contains("SignatureDoesNotMatch"));
    mock.lock().unwrap().bad_signatures = 0;
    let (s, _, _) =
        call(&app, "PUT", "/api/backup/s3/settings", Some(&admin), &[], Some(json!({"secretAccessKey": SECRET_KEY})))
            .await;
    assert_eq!(s, StatusCode::OK);

    // Each run is in the activity log.
    let (_, v, t) = call(&app, "GET", "/api/crane/activity?search=BACKUP%20S3", Some(&admin), &[], None).await;
    assert!(t.contains(&format!("s3://{BUCKET}/{key}")), "{v}");
    assert!(t.contains("failure"), "{t}");

    // Restore on a fresh instance: connection details in the body, setup token required.
    let b = AppState::open(config(&b_dir, true)).await.unwrap();
    let token = b.setup_token().unwrap().to_owned();
    let app_b = crane_server::api::router(b.clone());
    let restore = |key: &str, password: &str| {
        json!({
            "key": key,
            "password": password,
            "s3CompatibleHost": endpoint,
            "region": REGION,
            "bucketName": BUCKET,
            "accessKeyID": ACCESS_KEY,
            "secretAccessKey": SECRET_KEY,
            "pathStyle": true,
        })
    };
    let r = restore(&key, "archive-pw");
    assert_eq!(
        call(&app_b, "POST", "/api/backup/s3/restore", None, &[], Some(r.clone())).await.0,
        StatusCode::FORBIDDEN
    );
    let tok = [("X-Setup-Token", token.as_str())];
    let (s, _, t) = call(&app_b, "POST", "/api/backup/s3/restore", None, &tok, Some(restore("crane/none", "x"))).await;
    assert_eq!(s, StatusCode::NOT_FOUND, "{t}");
    let (s, _, t) = call(&app_b, "POST", "/api/backup/s3/restore", None, &tok, Some(restore(&key, "wrong"))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{t}");
    let (s, _, t) = call(&app_b, "POST", "/api/backup/s3/restore", None, &tok, Some(r)).await;
    assert_eq!(s, StatusCode::OK, "{t}");
    tokio::time::timeout(std::time::Duration::from_secs(1), b.restart_requested()).await.unwrap();
    b.store().close().await;
    drop((app_b, b));
    let b = AppState::open(config(&b_dir, true)).await.unwrap();
    assert!(b.setup_token().is_none(), "the administrator came back");
    let app_b = crane_server::api::router(b.clone());
    let admin_b = login(&app_b, "root", "a-very-long-password").await;
    // The restored settings work with this instance's key.
    let (s, v, _) = call(&app_b, "GET", "/api/backup/s3/backups", Some(&admin_b), &[], None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v.as_array().unwrap().len(), 2);

    // An administrator of a running instance restores with the stored settings.
    let (s, _, t) = call(&app, "POST", "/api/backup/s3/restore", Some(&admin), &[], Some(json!({"key": key}))).await;
    assert_eq!(s, StatusCode::OK, "{t}");
    tokio::time::timeout(std::time::Duration::from_secs(1), a.restart_requested()).await.unwrap();
    assert_eq!(mock.lock().unwrap().bad_signatures, 0);
}

/// Against a real S3-compatible server. Throwaway RustFS on loopback:
///
/// ```sh
/// docker run -d --name crane-s3-test --label crane.test=1 -p 127.0.0.1:19000:9000 \
///   -e RUSTFS_ACCESS_KEY=cranetest -e RUSTFS_SECRET_KEY=cranetest-secret rustfs/rustfs:latest
/// CRANE_TEST_S3=http://127.0.0.1:19000 CRANE_TEST_S3_ACCESS_KEY=cranetest \
///   CRANE_TEST_S3_SECRET_KEY=cranetest-secret \
///   cargo test -p crane-server --test backup_s3 -- --ignored real_s3
/// docker rm -f crane-s3-test
/// ```
///
/// `CRANE_TEST_S3_BUCKET` (default `crane-test`, created when missing) and
/// `CRANE_TEST_S3_REGION` (default `us-east-1`) are optional. Path-style addressing.
#[tokio::test]
#[ignore = "needs CRANE_TEST_S3 (an S3-compatible server)"]
async fn real_s3() {
    if std::env::var_os("CRANE_TEST_S3").is_none() {
        eprintln!("CRANE_TEST_S3 not set; skipping");
        return;
    }
    let endpoint = std::env::var("CRANE_TEST_S3").expect("CRANE_TEST_S3");
    let access = std::env::var("CRANE_TEST_S3_ACCESS_KEY").expect("CRANE_TEST_S3_ACCESS_KEY");
    let secret = std::env::var("CRANE_TEST_S3_SECRET_KEY").expect("CRANE_TEST_S3_SECRET_KEY");
    let bucket_name = std::env::var("CRANE_TEST_S3_BUCKET").unwrap_or_else(|_| "crane-test".into());
    let region = std::env::var("CRANE_TEST_S3_REGION").unwrap_or_else(|_| "us-east-1".into());
    let prefix = format!("run-{}/", std::process::id());

    let bucket = crane_server::s3::Bucket {
        endpoint: crane_server::s3::parse_endpoint(&endpoint, &region).unwrap(),
        region: region.clone(),
        name: bucket_name.clone(),
        path_style: true,
        credentials: crane_server::sigv4::Credentials {
            access_key_id: access.clone(),
            secret_access_key: secret.clone(),
        },
    };
    bucket.create().await.unwrap();
    // Something retention must leave alone.
    bucket.put(&format!("{prefix}notes.txt"), b"keep me".to_vec()).await.unwrap();

    let tmp = tempfile::tempdir().unwrap();
    let (a_dir, b_dir) = (tmp.path().join("a"), tmp.path().join("b"));
    let a = AppState::open(config(&a_dir, false)).await.unwrap();
    let app = crane_server::api::router(a.clone());
    let creds = json!({"Username": "root", "Password": "a-very-long-password"});
    assert!(call(&app, "POST", "/api/users/admin/init", None, &[], Some(creds)).await.0.is_success());
    let admin = login(&app, "root", "a-very-long-password").await;
    let settings = json!({
        "enabled": true, "cronRule": "0 3 * * *", "s3CompatibleHost": endpoint, "region": region,
        "bucketName": bucket_name, "prefix": prefix, "accessKeyID": access, "secretAccessKey": secret,
        "pathStyle": true, "password": "archive-pw", "keepLast": 1,
    });
    let (s, _, t) = call(&app, "PUT", "/api/backup/s3/settings", Some(&admin), &[], Some(settings)).await;
    assert_eq!(s, StatusCode::OK, "{t}");

    let (s, first, t) = call(&app, "POST", "/api/backup/s3/execute", Some(&admin), &[], None).await;
    assert_eq!(s, StatusCode::OK, "{t}");
    // Archive names have one-second resolution.
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let (s, second, t) = call(&app, "POST", "/api/backup/s3/execute", Some(&admin), &[], None).await;
    assert_eq!(s, StatusCode::OK, "{t}");
    assert_eq!(second["pruned"], 1, "{second}");
    let key = second["key"].as_str().unwrap().to_owned();
    assert_ne!(first["key"].as_str().unwrap(), key);

    let (s, v, t) = call(&app, "GET", "/api/backup/s3/backups", Some(&admin), &[], None).await;
    assert_eq!(s, StatusCode::OK, "{t}");
    let listed: Vec<&str> = v.as_array().unwrap().iter().map(|o| o["key"].as_str().unwrap()).collect();
    assert_eq!(listed, vec![key.as_str()]);
    let all = bucket.list(&prefix).await.unwrap();
    assert_eq!(all.len(), 2, "the archive and notes.txt: {all:?}");

    let b = AppState::open(config(&b_dir, true)).await.unwrap();
    let token = b.setup_token().unwrap().to_owned();
    let app_b = crane_server::api::router(b.clone());
    let restore = json!({
        "key": key, "password": "archive-pw", "s3CompatibleHost": endpoint, "region": region,
        "bucketName": bucket_name, "accessKeyID": access, "secretAccessKey": secret, "pathStyle": true,
    });
    let (s, _, t) =
        call(&app_b, "POST", "/api/backup/s3/restore", None, &[("X-Setup-Token", token.as_str())], Some(restore)).await;
    assert_eq!(s, StatusCode::OK, "{t}");
    tokio::time::timeout(std::time::Duration::from_secs(1), b.restart_requested()).await.unwrap();

    for o in all {
        bucket.delete(&o.key).await.unwrap();
    }
    assert!(bucket.list(&prefix).await.unwrap().is_empty());
}
