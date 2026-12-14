//! The compatible Kubernetes helper API (`/api/kubernetes/{id}/...`) against a throwaway
//! cluster (k3s in Docker, k3d, kind). Needs `CRANE_TEST_KUBECONFIG`. Creates the
//! namespaces `crane-kc-a` and `crane-kc-b` and deletes them at the end; drains and
//! uncordons the first node. Start a target with, for example:
//! `docker run -d --privileged -p 127.0.0.1:16443:6443 -e K3S_KUBECONFIG_OUTPUT=/o/kubeconfig.yaml
//! -e K3S_KUBECONFIG_MODE=644 -v $PWD:/o rancher/k3s:v1.33.6-k3s1 server --disable=traefik,metrics-server`
//! (then point the kubeconfig at port 16443).

use std::time::Duration;

use clap::Parser;
use crane_server::config::Config;
use crane_server::state::AppState;
use reqwest::Method;
use serde_json::{Value, json};

struct Srv {
    base: String,
    http: reqwest::Client,
}

impl Srv {
    async fn req(&self, auth: &str, m: Method, path: &str, body: Option<Value>) -> (u16, Value) {
        let mut r = self.http.request(m, format!("{}{path}", self.base)).header("Authorization", auth);
        if let Some(b) = body {
            r = r.json(&b);
        }
        let res = r.send().await.unwrap();
        let s = res.status().as_u16();
        (s, res.json().await.unwrap_or(Value::Null))
    }

    async fn login(&self, user: &str, pw: &str) -> String {
        let (_, jwt) = self.req("", Method::POST, "/api/auth", Some(json!({"Username": user, "Password": pw}))).await;
        format!("Bearer {}", jwt["jwt"].as_str().unwrap())
    }
}

fn names(v: &Value, key: &str) -> Vec<String> {
    v.as_array().unwrap().iter().filter_map(|x| x[key].as_str().map(str::to_owned)).collect()
}

#[tokio::test]
#[ignore = "needs CRANE_TEST_KUBECONFIG pointing at a throwaway cluster"]
async fn kubernetes_helpers() {
    use Method as M;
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
        AppState::from_parts(config, store, crane_store::crypto::SecretBox::new(&[7u8; 32]).unwrap()).await.unwrap();
    let app = crane_server::api::router(state);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    let s = Srv { base, http: reqwest::Client::new() };
    let admin = s.login("admin", "admin-password-123").await;
    let (_, env) = s
        .req(
            &admin,
            M::POST,
            "/api/crane/environments",
            Some(json!({"name": "k", "kind": "kubernetes_kubeconfig", "url": "", "kubeconfig": kubeconfig})),
        )
        .await;
    let id = env["id"].as_i64().unwrap();
    let k = |p: &str| format!("/api/kubernetes/{id}{p}");
    let (a, b) = ("crane-kc-a", "crane-kc-b");

    // Cluster information.
    let (st, v) = s.req(&admin, M::GET, &k("/version"), None).await;
    assert_eq!(st, 200, "{v}");
    assert!(v["gitVersion"].as_str().unwrap().starts_with('v'));
    assert_eq!(v["supportsPodRestart"], false);
    assert_eq!(s.req(&admin, M::GET, &k("/rbac_enabled"), None).await.1, true);

    // Namespaces with quotas.
    let (st, v) = s
        .req(
            &admin,
            M::POST,
            &k("/namespaces"),
            Some(json!({"Name": a, "Owner": "ana", "ResourceQuota": {"enabled": true, "cpu": "1", "memory": "1Gi"}})),
        )
        .await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["metadata"]["name"], a);
    let (st, _) = s.req(&admin, M::POST, &k("/namespaces"), Some(json!({"name": b}))).await;
    assert_eq!(st, 200);
    assert_eq!(s.req(&admin, M::POST, &k("/namespaces"), Some(json!({"name": b}))).await.0, 409);
    assert_eq!(s.req(&admin, M::POST, &k("/namespaces"), Some(json!({"name": "Bad_Name"}))).await.0, 400);
    let (st, list) = s.req(&admin, M::GET, &k("/namespaces?withResourceQuota=true"), None).await;
    assert_eq!(st, 200, "{list}");
    let ns_a = list.as_array().unwrap().iter().find(|n| n["Name"] == a).unwrap().clone();
    assert_eq!(ns_a["NamespaceOwner"], "ana");
    assert_eq!(ns_a["ResourceQuota"]["spec"]["hard"]["limits.cpu"], "1");
    assert_eq!(ns_a["Status"]["phase"], "Active");
    let sys = list.as_array().unwrap().iter().find(|n| n["Name"] == "kube-system").unwrap();
    assert_eq!(sys["IsSystem"], true);
    assert!(list.as_array().unwrap().iter().any(|n| n["Name"] == "default" && n["IsDefault"] == true));
    let (_, count) = s.req(&admin, M::GET, &k("/namespaces/count"), None).await;
    assert_eq!(count.as_u64().unwrap() as usize, list.as_array().unwrap().len());
    let (st, v) = s
        .req(
            &admin,
            M::PUT,
            &k(&format!("/namespaces/{a}")),
            Some(json!({"ResourceQuota": {"enabled": true, "cpu": "2", "memory": "2Gi"}})),
        )
        .await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["ResourceQuota"]["spec"]["hard"]["requests.memory"], "2Gi");
    let (_, rq) = s.req(&admin, M::GET, &k(&format!("/namespaces/{a}/resource_quotas")), None).await;
    assert_eq!(rq["items"].as_array().unwrap().len(), 1);
    let (_, v) = s
        .req(
            &admin,
            M::PUT,
            &k(&format!("/namespaces/{b}")),
            Some(json!({"Annotations": {"Team": "B"}, "Owner": "bob"})),
        )
        .await;
    assert_eq!((v["Annotations"]["Team"].as_str(), v["NamespaceOwner"].as_str()), (Some("B"), Some("bob")));
    assert_eq!(
        s.req(&admin, M::PUT, &k(&format!("/namespaces/{b}/system")), Some(json!({"System": true}))).await.0,
        204
    );
    assert_eq!(s.req(&admin, M::GET, &k(&format!("/namespaces/{b}")), None).await.1["IsSystem"], true);
    assert_eq!(s.req(&admin, M::DELETE, &k("/namespaces"), Some(json!([b]))).await.0, 400, "system namespace");
    assert_eq!(
        s.req(&admin, M::PUT, &k(&format!("/namespaces/{b}/system")), Some(json!({"System": false}))).await.0,
        204
    );
    assert_eq!(s.req(&admin, M::DELETE, &k("/namespaces"), Some(json!(["kube-system"]))).await.0, 400);

    // ConfigMaps and Secrets.
    let (st, v) = s
        .req(
            &admin,
            M::POST,
            &k(&format!("/namespaces/{a}/configmaps")),
            Some(json!({"Name": "settings", "Data": {"App.Conf": "x=1"}})),
        )
        .await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["Data"]["App.Conf"], "x=1");
    let (st, v) = s
        .req(
            &admin,
            M::PUT,
            &k(&format!("/namespaces/{a}/configmaps/settings")),
            Some(json!({"Labels": {"tier": "web"}})),
        )
        .await;
    assert_eq!(st, 200, "{v}");
    assert_eq!((v["Data"]["App.Conf"].as_str(), v["Labels"]["tier"].as_str()), (Some("x=1"), Some("web")));
    let (st, v) = s
        .req(
            &admin,
            M::POST,
            &k(&format!("/namespaces/{a}/secrets")),
            Some(json!({"Name": "creds", "Data": {"token": "t0p"}})),
        )
        .await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["SecretType"], "Opaque");
    let (_, v) = s.req(&admin, M::GET, &k(&format!("/namespaces/{a}/secrets/creds")), None).await;
    assert_eq!(v["Data"]["token"], "t0p");
    let (st, _) = s
        .req(
            &admin,
            M::PUT,
            &k(&format!("/namespaces/{a}/secrets/creds")),
            Some(json!({"SecretType": "kubernetes.io/tls"})),
        )
        .await;
    assert_eq!(st, 400, "type is immutable");

    // Services and Ingresses.
    let svc = json!({"Name": "web", "Type": "ClusterIP", "Selector": {"app": "web"}, "Ports": [{"Name": "http", "Port": 80, "TargetPort": "80", "Protocol": "TCP"}]});
    assert_eq!(s.req(&admin, M::POST, &k(&format!("/namespaces/{a}/services")), Some(svc)).await.0, 204);
    let upd = json!({"Name": "web", "Type": "NodePort", "Selector": {"app": "web"}, "Ports": [{"Name": "http", "Port": 8080, "TargetPort": "80"}]});
    assert_eq!(s.req(&admin, M::PUT, &k(&format!("/namespaces/{a}/services")), Some(upd)).await.0, 204);
    let (_, v) = s.req(&admin, M::GET, &k(&format!("/namespaces/{a}/services")), None).await;
    assert_eq!((v[0]["Type"].as_str(), v[0]["Ports"][0]["Port"].as_i64()), (Some("NodePort"), Some(8080)));
    assert!(v[0]["ClusterIPs"].as_array().is_some_and(|c| !c.is_empty()));
    let ing = json!({"Name": "web", "Hosts": ["web.example"], "Paths": [{"Host": "web.example", "Path": "/", "PathType": "Prefix", "ServiceName": "web", "Port": 8080}]});
    let (st, v) = s.req(&admin, M::POST, &k(&format!("/namespaces/{a}/ingresses")), Some(ing)).await;
    assert_eq!(st, 204, "{v}");
    let (_, v) = s.req(&admin, M::GET, &k(&format!("/namespaces/{a}/ingresses/web")), None).await;
    assert_eq!(
        (v["Paths"][0]["ServiceName"].as_str(), v["Paths"][0]["HasService"].as_bool()),
        (Some("web"), Some(true))
    );
    let ing2 =
        json!({"Name": "web", "Paths": [{"Host": "other.example", "Path": "/x", "ServiceName": "web", "Port": 8080}]});
    assert_eq!(s.req(&admin, M::PUT, &k(&format!("/namespaces/{a}/ingresses")), Some(ing2)).await.0, 204);
    let (_, v) = s.req(&admin, M::GET, &k("/ingresses"), None).await;
    let web = v.as_array().unwrap().iter().find(|i| i["Namespace"] == a).unwrap();
    assert_eq!(web["Hosts"], json!(["other.example"]));
    assert_eq!(s.req(&admin, M::GET, &k("/ingressclasses"), None).await.0, 200);

    // A workload using the ConfigMap and a claim, created through the raw proxy.
    let deploy = json!({
        "apiVersion": "apps/v1", "kind": "Deployment",
        "metadata": {"name": "web", "labels": {"crane.dev/stack": "shop"}},
        "spec": {"replicas": 1, "selector": {"matchLabels": {"app": "web"}},
            "template": {"metadata": {"labels": {"app": "web"}}, "spec": {
                "containers": [{"name": "web", "image": "rancher/mirrored-pause:3.6",
                    "envFrom": [{"configMapRef": {"name": "settings"}}],
                    "resources": {"limits": {"cpu": "100m", "memory": "64Mi"}}}],
                "volumes": [{"name": "data", "persistentVolumeClaim": {"claimName": "data"}}]}}}
    });
    let pvc = json!({"apiVersion": "v1", "kind": "PersistentVolumeClaim", "metadata": {"name": "data"},
        "spec": {"accessModes": ["ReadWriteOnce"], "resources": {"requests": {"storage": "1Gi"}}}});
    let raw = |p: &str| format!("/api/endpoints/{id}/kubernetes{p}");
    let (st, v) =
        s.req(&admin, M::POST, &raw(&format!("/api/v1/namespaces/{a}/persistentvolumeclaims")), Some(pvc)).await;
    assert_eq!(st, 201, "{v}");
    let (st, v) =
        s.req(&admin, M::POST, &raw(&format!("/apis/apps/v1/namespaces/{a}/deployments")), Some(deploy)).await;
    assert_eq!(st, 201, "{v}");
    let mut pods = Value::Null;
    for _ in 0..60 {
        pods = s.req(&admin, M::GET, &k(&format!("/namespaces/{a}/pods")), None).await.1;
        if pods["items"].as_array().is_some_and(|i| !i.is_empty()) {
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    assert_eq!(pods["kind"], "PodList");
    let pod = pods["items"][0]["metadata"]["name"].as_str().expect("a pod of the deployment").to_owned();
    let (_, apps) = s.req(&admin, M::GET, &k(&format!("/applications?namespace={a}")), None).await;
    let web = &apps[0];
    assert_eq!(
        (web["Name"].as_str(), web["Kind"].as_str(), web["StackName"].as_str()),
        (Some("web"), Some("Deployment"), Some("shop"))
    );
    assert_eq!((web["ServiceName"].as_str(), web["TotalPodsCount"].as_i64()), (Some("web"), Some(1)));
    assert_eq!(s.req(&admin, M::GET, &k(&format!("/applications/count?namespace={a}")), None).await.1, 1);
    let (_, svcs) = s.req(&admin, M::GET, &k("/services?withApplications=true"), None).await;
    let web_svc = svcs.as_array().unwrap().iter().find(|x| x["Namespace"] == a).unwrap();
    assert_eq!(web_svc["Applications"][0]["Name"], "web");
    let (_, cms) = s.req(&admin, M::GET, &k("/configmaps?isUsed=true"), None).await;
    let settings = cms.as_array().unwrap().iter().find(|c| c["Namespace"] == a && c["Name"] == "settings").unwrap();
    assert_eq!((settings["IsUsed"].as_bool(), settings["ConfigurationOwner"].as_str()), (Some(true), Some("web")));
    let (_, vols) = s.req(&admin, M::GET, &k("/volumes?withApplications=true"), None).await;
    let data_vol = &vols[format!("{a}/data")];
    assert_eq!(data_vol["persistentVolumeClaim"]["storage"], 1 << 30);
    assert_eq!(data_vol["persistentVolumeClaim"]["owningApplications"][0]["Name"], "web");
    assert_eq!(s.req(&admin, M::GET, &k(&format!("/volumes/{a}/data")), None).await.0, 200);

    // Deployments: read, scale, roll back; storage, capacity and logs.
    let (st, v) = s.req(&admin, M::GET, &k(&format!("/namespaces/{a}/deployments/web")), None).await;
    assert_eq!((st, v["spec"]["replicas"].as_i64()), (200, Some(1)), "{v}");
    assert!(
        s.req(&admin, M::GET, &k("/deployments"), None).await.1["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["metadata"]["name"] == "web")
    );
    let (st, v) = s
        .req(&admin, M::PUT, &k(&format!("/namespaces/{a}/deployments/web/scale")), Some(json!({"Replicas": 2})))
        .await;
    assert_eq!((st, v["spec"]["replicas"].as_i64()), (200, Some(2)), "{v}");
    assert_eq!(
        s.req(&admin, M::PUT, &k(&format!("/namespaces/{a}/deployments/web/scale")), Some(json!({"replicas": -1})))
            .await
            .0,
        400
    );
    assert_eq!(
        s.req(&admin, M::POST, &k(&format!("/namespaces/{a}/deployments/web/rollback")), None).await.0,
        400,
        "no earlier revision yet"
    );
    let bump = json!({"spec": {"template": {"metadata": {"annotations": {"crane.test/rev": "2"}}}}});
    let res = s
        .http
        .patch(format!("{}{}", s.base, raw(&format!("/apis/apps/v1/namespaces/{a}/deployments/web"))))
        .header("Authorization", &admin)
        .header("Content-Type", "application/merge-patch+json")
        .body(bump.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 200, "{}", res.text().await.unwrap());
    tokio::time::sleep(Duration::from_secs(2)).await;
    let (st, v) = s.req(&admin, M::POST, &k(&format!("/namespaces/{a}/deployments/web/rollback")), None).await;
    assert_eq!(st, 200, "{v}");
    let ann = &v["spec"]["template"]["metadata"]["annotations"];
    assert!(ann.is_null() || ann.get("crane.test/rev").is_none(), "{v}");
    let (_, rs) = s.req(&admin, M::GET, &k(&format!("/namespaces/{a}/replicasets")), None).await;
    assert!(!rs["items"].as_array().unwrap().is_empty());
    let (_, v) = s.req(&admin, M::GET, &k("/persistent_volume_claims"), None).await;
    assert!(v["items"].as_array().unwrap().iter().any(|c| c["metadata"]["name"] == "data"));
    assert_eq!(s.req(&admin, M::GET, &k("/storage_classes"), None).await.0, 200);
    assert_eq!(s.req(&admin, M::GET, &k("/persistent_volumes"), None).await.0, 200);
    assert_eq!(s.req(&admin, M::GET, &k("/jobs"), None).await.1["kind"], "JobList");
    assert_eq!(s.req(&admin, M::GET, &k("/cron_jobs"), None).await.1["kind"], "CronJobList");
    let (_, lim) = s.req(&admin, M::GET, &k("/max_resource_limits"), None).await;
    assert!(lim["CPU"].as_i64().unwrap() > 0 && lim["Memory"].as_i64().unwrap() > 0, "{lim}");
    let (_, per_node) = s.req(&admin, M::GET, &k("/nodes_limits"), None).await;
    assert_eq!(per_node.as_object().unwrap().len(), 1);
    // The target runs without metrics-server.
    assert_eq!(s.req(&admin, M::GET, &k("/metrics/nodes"), None).await.0, 404);
    let res = s
        .http
        .get(format!("{}{}", s.base, k(&format!("/namespaces/{a}/pods/{pod}/log?tailLines=10"))))
        .header("Authorization", &admin)
        .send()
        .await
        .unwrap();
    assert!(res.status().as_u16() == 200 || res.status().as_u16() == 400, "{}", res.status());
    assert_eq!(s.req(&admin, M::GET, &k(&format!("/volumes/{a}/nope")), None).await.0, 404);
    let (_, dash) = s.req(&admin, M::GET, &k("/dashboard"), None).await;
    assert!(dash["applicationsCount"].as_i64().unwrap() >= 1 && dash["configMapsCount"].as_i64().unwrap() >= 1);
    assert!(dash["volumesCount"].as_i64().unwrap() >= 1);
    let (st, ev) = s.req(&admin, M::GET, &k(&format!("/namespaces/{a}/events")), None).await;
    assert_eq!(st, 200);
    assert!(ev.as_array().is_some());
    let (_, nodes) = s.req(&admin, M::GET, &k("/nodes"), None).await;
    let node = nodes[0]["metadata"]["name"].as_str().unwrap().to_owned();
    let (st, roles) = s.req(&admin, M::GET, &k("/clusterroles"), None).await;
    assert_eq!(st, 200);
    assert!(roles.as_array().unwrap().iter().any(|r| r["isSystem"] == true));
    assert_eq!(s.req(&admin, M::GET, &k("/clusterrolebindings"), None).await.0, 200);
    assert_eq!(s.req(&admin, M::GET, &k("/roles"), None).await.0, 200);
    assert_eq!(s.req(&admin, M::GET, &k("/rolebindings"), None).await.0, 200);
    let (_, sas) = s.req(&admin, M::GET, &k("/serviceaccounts"), None).await;
    assert!(sas.as_array().unwrap().iter().any(|x| x["namespace"] == a && x["name"] == "default"));

    // A read-only user granted namespace A.
    let (_, u) = s
        .req(&admin, M::POST, "/api/users", Some(json!({"Username": "dev", "Password": "dev-password-123", "Role": 2})))
        .await;
    let uid = u["Id"].as_i64().unwrap();
    s.req(
        &admin,
        M::POST,
        "/api/crane/role-bindings",
        Some(json!({"subject": {"kind": "user", "id": uid}, "scope": {"kind": "environment", "id": id}, "role": "read_only_user"})),
    )
    .await;
    s.req(
        &admin,
        M::PUT,
        &format!("/api/crane/environments/{id}/namespaces/{a}/access"),
        Some(json!({"users": [uid]})),
    )
    .await;
    let dev = s.login("dev", "dev-password-123").await;
    let (_, list) = s.req(&dev, M::GET, &k("/namespaces"), None).await;
    let mut seen = names(&list, "Name");
    seen.sort();
    assert_eq!(seen, [a, "default"]);
    let (_, secrets) = s.req(&dev, M::GET, &k("/secrets"), None).await;
    assert!(secrets.as_array().unwrap().iter().all(|x| x["Namespace"] == a || x["Namespace"] == "default"));
    let creds = secrets.as_array().unwrap().iter().find(|x| x["Name"] == "creds").unwrap();
    assert!(creds.get("Data").is_none(), "no secret values without secret.read");
    assert_eq!(s.req(&dev, M::GET, &k(&format!("/namespaces/{b}/secrets")), None).await.0, 403);
    assert_eq!(s.req(&dev, M::GET, &k(&format!("/namespaces/{b}")), None).await.0, 403);
    assert_eq!(s.req(&dev, M::GET, &k("/clusterroles"), None).await.0, 403);
    assert_eq!(s.req(&dev, M::GET, &k("/nodes"), None).await.0, 200);
    assert_eq!(s.req(&dev, M::GET, &k("/applications"), None).await.1.as_array().unwrap().len(), 1);
    let cm = json!({"Name": "nope"});
    assert_eq!(s.req(&dev, M::POST, &k(&format!("/namespaces/{a}/configmaps")), Some(cm)).await.0, 403);
    assert_eq!(s.req(&dev, M::DELETE, &k(&format!("/namespaces/{a}/pods/{pod}")), None).await.0, 403);
    assert_eq!(s.req(&dev, M::POST, &k(&format!("/nodes/{node}/drain")), Some(json!({}))).await.0, 403);
    assert_eq!(s.req(&dev, M::POST, &k("/namespaces"), Some(json!({"Name": "x"}))).await.0, 403);

    // Deletes.
    assert_eq!(s.req(&admin, M::DELETE, &k(&format!("/namespaces/{a}/pods/{pod}")), None).await.0, 204);
    assert_eq!(s.req(&admin, M::POST, &k("/ingresses/delete"), Some(json!({a: ["web"]}))).await.0, 204);
    assert_eq!(s.req(&admin, M::POST, &k("/services/delete"), Some(json!({a: ["web", "missing"]}))).await.0, 204);
    assert_eq!(s.req(&admin, M::GET, &k(&format!("/namespaces/{a}/services")), None).await.1, json!([]));
    assert_eq!(s.req(&admin, M::DELETE, &k(&format!("/namespaces/{a}/configmaps/settings")), None).await.0, 204);
    assert_eq!(s.req(&admin, M::DELETE, &k(&format!("/namespaces/{a}/secrets/creds")), None).await.0, 204);
    assert_eq!(s.req(&admin, M::GET, &k(&format!("/namespaces/{a}/secrets/creds")), None).await.0, 404);

    // Drain the node, then make it schedulable again.
    let (st, v) =
        s.req(&admin, M::POST, &k(&format!("/nodes/{node}/drain")), Some(json!({"IgnoreDaemonSets": true}))).await;
    assert_eq!(st, 204, "{v}");
    let (_, n) = s.req(&admin, M::GET, &k("/nodes"), None).await;
    assert_eq!(n[0]["spec"]["unschedulable"], true);
    s.req(&admin, M::POST, &format!("/api/crane/environments/{id}/nodes/{node}/uncordon"), None).await;

    let (st, v) = s.req(&admin, M::DELETE, &k("/namespaces"), Some(json!([a, b]))).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v, json!([a, b]));
}
