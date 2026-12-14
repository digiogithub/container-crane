//! The compatible Kubernetes helper API (`/api/kubernetes/{id}/...`) against a throwaway
//! cluster (k3s in Docker, k3d, kind). Needs `CRANE_TEST_KUBECONFIG`. Creates the
//! namespaces `crane-kc-a` and `crane-kc-b` and deletes them at the end; drains and
//! uncordons the first node; `kubernetes_helpers_storage_and_policies` uses `crane-kc-c`
//! and `rbac_objects_are_deleted` `crane-kc-d`, both with cluster-scoped test objects
//! named `crane-kc-*` (the tests take turns, as one
//! drains the node and the other switches the default storage class). Start a target
//! with, for example:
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

/// Serialises the tests: they change cluster-wide state.
static CLUSTER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Starts a server with an administrator and the target cluster as an environment.
async fn start() -> (Srv, tempfile::TempDir, String, i64) {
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
    (s, dir, admin, id)
}

#[tokio::test]
#[ignore = "needs CRANE_TEST_KUBECONFIG pointing at a throwaway cluster"]
async fn kubernetes_helpers() {
    if std::env::var_os("CRANE_TEST_KUBECONFIG").is_none() {
        eprintln!("CRANE_TEST_KUBECONFIG not set; skipping");
        return;
    }
    use Method as M;
    let _turn = CLUSTER.lock().await;
    let (s, _dir, admin, id) = start().await;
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
    assert_eq!(web["Pods"][0]["Name"].as_str(), Some(pod.as_str()), "{web}");
    assert_eq!(web["Configurations"], json!([{"Kind": "ConfigMap", "Name": "settings"}]));
    assert!(web["PublishedPorts"].as_array().is_some_and(|p| !p.is_empty()), "{web}");
    if web["Pods"][0]["Status"] == "Running" {
        assert_eq!(web["Resource"]["CpuLimit"], 0.1);
    }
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
    // Storage lists use the reference's shapes (arrays of K8s* objects, not raw lists).
    let (_, v) = s.req(&admin, M::GET, &k("/persistent_volume_claims"), None).await;
    let data = v.as_array().unwrap().iter().find(|c| c["name"] == "data").cloned().expect("the claim is listed");
    assert_eq!(data["namespace"], a);
    assert_eq!(data["humanReadableAccessModes"], json!(["ReadWriteOnce"]));
    assert_eq!(data["owningApplications"][0]["Name"], "web", "{data}");
    let (st, one) = s.req(&admin, M::GET, &k(&format!("/namespaces/{a}/persistent_volume_claims/data")), None).await;
    assert_eq!((st, &one["name"], &one["owningApplications"][0]["Name"]), (200, &json!("data"), &json!("web")));
    let (_, ns_claims) = s.req(&admin, M::GET, &k(&format!("/namespaces/{a}/persistent_volume_claims")), None).await;
    assert_eq!(ns_claims.as_array().map(Vec::len), Some(1), "{ns_claims}");
    let (_, classes) = s.req(&admin, M::GET, &k("/storage_classes"), None).await;
    let lp = classes.as_array().unwrap().iter().find(|c| c["name"] == "local-path").cloned().expect("k3s class");
    assert_eq!((lp["provisioner"].as_str(), lp["isDefault"].as_bool()), (Some("rancher.io/local-path"), Some(true)));
    let (st, one) = s.req(&admin, M::GET, &k("/storage_classes/local-path"), None).await;
    assert_eq!((st, &one["volumeBindingMode"]), (200, &json!("WaitForFirstConsumer")), "{one}");
    assert_eq!(s.req(&admin, M::GET, &k("/storage_classes/crane-kc-none"), None).await.0, 404);
    let (st, pvs) = s.req(&admin, M::GET, &k("/persistent_volumes"), None).await;
    assert!(st == 200 && pvs.is_array(), "{pvs}");
    // Jobs and cron jobs in the reference's shapes; a cron job's jobs are listed under it
    // and left out of the job list unless includeCronJobChildren is set.
    let tpl = json!({"spec": {"restartPolicy": "Never", "containers": [{"name": "run",
        "image": "rancher/mirrored-pause:3.6", "command": ["/pause"], "args": ["--x"]}]}});
    let job = |name: &str, owner: Option<(&str, &str)>| {
        let mut j = json!({"apiVersion": "batch/v1", "kind": "Job", "metadata": {"name": name},
            "spec": {"backoffLimit": 2, "template": tpl}});
        if let Some((cname, uid)) = owner {
            j["metadata"]["ownerReferences"] =
                json!([{"apiVersion": "batch/v1", "kind": "CronJob", "name": cname, "uid": uid}]);
        }
        j
    };
    let jobs_url = raw(&format!("/apis/batch/v1/namespaces/{a}/jobs"));
    assert_eq!(s.req(&admin, M::POST, &jobs_url, Some(job("once", None))).await.0, 201);
    let cron = json!({"apiVersion": "batch/v1", "kind": "CronJob", "metadata": {"name": "nightly"},
        "spec": {"schedule": "0 3 * * *", "timeZone": "Europe/Madrid", "suspend": true,
            "jobTemplate": {"spec": {"template": tpl}}}});
    let (st, cj) = s.req(&admin, M::POST, &raw(&format!("/apis/batch/v1/namespaces/{a}/cronjobs")), Some(cron)).await;
    assert_eq!(st, 201, "{cj}");
    let child = job("nightly-1", Some(("nightly", cj["metadata"]["uid"].as_str().unwrap())));
    assert_eq!(s.req(&admin, M::POST, &jobs_url, Some(child)).await.0, 201);
    let (st, list) = s.req(&admin, M::GET, &k(&format!("/jobs?namespace={a}")), None).await;
    assert_eq!(st, 200, "{list}");
    assert_eq!(names(&list, "Name"), ["once"]);
    let once = &list[0];
    assert_eq!(
        (&once["Namespace"], &once["Command"], &once["BackoffLimit"]),
        (&json!(a), &json!("/pause --x"), &json!(2))
    );
    assert_eq!((&once["IsSystem"], &once["Container"]["name"]), (&json!(false), &json!("run")), "{once}");
    assert!(["Pending", "Running"].contains(&once["Status"].as_str().unwrap()), "{once}");
    let (_, all) = s.req(&admin, M::GET, &k(&format!("/jobs?namespace={a}&includeCronJobChildren=true")), None).await;
    assert_eq!(all.as_array().map(Vec::len), Some(2), "{all}");
    let (st, crons) = s.req(&admin, M::GET, &k("/cron_jobs"), None).await;
    assert_eq!(st, 200, "{crons}");
    let n = crons.as_array().unwrap().iter().find(|c| c["Name"] == "nightly").expect("the cron job");
    assert_eq!(
        (&n["Schedule"], &n["Timezone"], &n["Suspend"]),
        (&json!("0 3 * * *"), &json!("Europe/Madrid"), &json!(true))
    );
    assert_eq!((n["Jobs"].as_array().map(Vec::len), &n["Jobs"][0]["Name"]), (Some(1), &json!("nightly-1")), "{n}");
    let (_, sys) = s.req(&admin, M::GET, &k("/jobs?namespace=kube-system&includeCronJobChildren=true"), None).await;
    assert!(sys.as_array().unwrap().iter().all(|j| j["IsSystem"] == true), "{sys}");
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

    // A pod no controller recreates blocks a drain without Force: nothing changes.
    let bare = json!({"apiVersion": "v1", "kind": "Pod", "metadata": {"name": "bare"},
        "spec": {"containers": [{"name": "p", "image": "rancher/mirrored-pause:3.6",
            "resources": {"limits": {"cpu": "10m", "memory": "16Mi"}}}]}});
    let (st, v) = s.req(&admin, M::POST, &raw(&format!("/api/v1/namespaces/{a}/pods")), Some(bare)).await;
    assert_eq!(st, 201, "{v}");
    let (st, v) = s.req(&admin, M::POST, &k(&format!("/nodes/{node}/drain")), Some(json!({"Force": false}))).await;
    assert_eq!(st, 409, "{v}");
    assert!(v.to_string().contains(&format!("{a}/bare")), "{v}");
    let (_, n) = s.req(&admin, M::GET, &k("/nodes"), None).await;
    assert_ne!(n[0]["spec"]["unschedulable"], true, "a blocked drain does not cordon");

    // Drain the node with options, then make it schedulable again.
    let opts = json!({"IgnoreDaemonSets": true, "Force": true, "GracePeriodSeconds": 0, "TimeoutSeconds": 30});
    let (st, v) = s.req(&admin, M::POST, &k(&format!("/nodes/{node}/drain")), Some(opts)).await;
    assert_eq!(st, 204, "{v}");
    let bare_gone =
        || async { s.req(&admin, M::GET, &raw(&format!("/api/v1/namespaces/{a}/pods/bare")), None).await.0 == 404 };
    assert!(eventually(bare_gone).await, "the unmanaged pod is removed");
    let (_, n) = s.req(&admin, M::GET, &k("/nodes"), None).await;
    assert_eq!(n[0]["spec"]["unschedulable"], true);
    s.req(&admin, M::POST, &format!("/api/crane/environments/{id}/nodes/{node}/uncordon"), None).await;

    let (st, v) = s.req(&admin, M::DELETE, &k("/namespaces"), Some(json!([a, b]))).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v, json!([a, b]));
}

/// Waits until `f` returns true (up to a minute).
async fn eventually<F, Fut>(mut f: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    for _ in 0..60 {
        if f().await {
            return true;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    false
}

#[tokio::test]
#[ignore = "needs CRANE_TEST_KUBECONFIG pointing at a throwaway cluster"]
async fn kubernetes_helpers_storage_and_policies() {
    if std::env::var_os("CRANE_TEST_KUBECONFIG").is_none() {
        eprintln!("CRANE_TEST_KUBECONFIG not set; skipping");
        return;
    }
    use Method as M;
    let _turn = CLUSTER.lock().await;
    let (s, _dir, admin, id) = start().await;
    let k = |p: &str| format!("/api/kubernetes/{id}{p}");
    let raw = |p: &str| format!("/api/endpoints/{id}/kubernetes{p}");
    let c = "crane-kc-c";
    let (st, v) = s.req(&admin, M::POST, &k("/namespaces"), Some(json!({"Name": c}))).await;
    assert_eq!(st, 200, "{v}");

    // Resource over-commit: allowed by default; when off, quotas must fit the capacity
    // minus the reserve.
    let (st, v) = s.req(&admin, M::GET, &k("/resource_overcommit"), None).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!((v["enabled"].as_bool(), v["reservePercent"].as_i64()), (Some(true), Some(20)));
    let cpu = v["capacity"]["cpu"].as_i64().unwrap();
    assert!(cpu > 0, "{v}");
    let big = format!("{}m", cpu * 2);
    let quota = |cpu: &str| json!({"ResourceQuota": {"enabled": true, "cpu": cpu, "memory": "64Mi"}});
    assert_eq!(
        s.req(&admin, M::PUT, &k(&format!("/namespaces/{c}")), Some(quota(&big))).await.0,
        200,
        "over-commit allowed"
    );
    let (st, v) =
        s.req(&admin, M::PUT, &k("/resource_overcommit"), Some(json!({"enabled": false, "reservePercent": 20}))).await;
    assert_eq!(st, 200, "{v}");
    let (st, v) = s.req(&admin, M::PUT, &k(&format!("/namespaces/{c}")), Some(quota(&big))).await;
    assert_eq!(st, 400, "{v}");
    assert!(v.to_string().contains("over-commit"), "{v}");
    assert_eq!(s.req(&admin, M::PUT, &k(&format!("/namespaces/{c}")), Some(quota("10m"))).await.0, 200);
    assert_eq!(
        s.req(&admin, M::PUT, &k("/resource_overcommit"), Some(json!({"enabled": true, "reservePercent": 95}))).await.0,
        400
    );
    s.req(&admin, M::PUT, &k("/resource_overcommit"), Some(json!({"enabled": true}))).await;
    assert_eq!(
        s.req(&admin, M::PUT, &k(&format!("/namespaces/{c}")), Some(json!({"ResourceQuota": {"enabled": false}})))
            .await
            .0,
        200
    );

    // A standard user granted namespace C.
    let (_, u) = s
        .req(&admin, M::POST, "/api/users", Some(json!({"Username": "ops", "Password": "ops-password-123", "Role": 2})))
        .await;
    let uid = u["Id"].as_i64().unwrap();
    s.req(
        &admin,
        M::POST,
        "/api/crane/role-bindings",
        Some(json!({"subject": {"kind": "user", "id": uid}, "scope": {"kind": "environment", "id": id}, "role": "standard_user"})),
    )
    .await;
    s.req(
        &admin,
        M::PUT,
        &format!("/api/crane/environments/{id}/namespaces/{c}/access"),
        Some(json!({"users": [uid]})),
    )
    .await;
    let ops = s.login("ops", "ops-password-123").await;

    // Ingress controllers: detection, environment and namespace policy, enforcement.
    let class = json!({"apiVersion": "networking.k8s.io/v1", "kind": "IngressClass",
        "metadata": {"name": "crane-kc-nginx"}, "spec": {"controller": "k8s.io/ingress-nginx"}});
    let (st, v) = s.req(&admin, M::POST, &raw("/apis/networking.k8s.io/v1/ingressclasses"), Some(class)).await;
    assert_eq!(st, 201, "{v}");
    let find = |v: &Value| v.as_array().unwrap().iter().find(|x| x["ClassName"] == "crane-kc-nginx").cloned();
    let (st, v) = s.req(&admin, M::GET, &k("/ingresscontrollers"), None).await;
    assert_eq!(st, 200, "{v}");
    let ctl = find(&v).expect("the new class");
    assert_eq!(
        (ctl["Name"].as_str(), ctl["Type"].as_str(), ctl["New"].as_bool(), ctl["Availability"].as_bool()),
        (Some("k8s.io/ingress-nginx"), Some("nginx"), Some(true), Some(true))
    );
    let block = json!([{"Name": "k8s.io/ingress-nginx", "ClassName": "crane-kc-nginx", "Type": "nginx", "Availability": false}]);
    assert_eq!(s.req(&ops, M::PUT, &k("/ingresscontrollers"), Some(block.clone())).await.0, 403);
    assert_eq!(s.req(&admin, M::PUT, &k("/ingresscontrollers"), Some(block.clone())).await.0, 204);
    let ctl = find(&s.req(&admin, M::GET, &k("/ingresscontrollers"), None).await.1).unwrap();
    assert_eq!((ctl["New"].as_bool(), ctl["Availability"].as_bool()), (Some(false), Some(false)));
    assert!(find(&s.req(&admin, M::GET, &k("/ingresscontrollers?allowedOnly=true"), None).await.1).is_none());
    let ing = json!({"Name": "web", "ClassName": "crane-kc-nginx", "Paths": [{"Host": "w.example", "Path": "/", "ServiceName": "web", "Port": 80}]});
    let (st, v) = s.req(&ops, M::POST, &k(&format!("/namespaces/{c}/ingresses")), Some(ing.clone())).await;
    assert_eq!(st, 403, "blocked class: {v}");
    let allow = json!([{"ClassName": "crane-kc-nginx", "Availability": true}]);
    assert_eq!(s.req(&admin, M::PUT, &k("/ingresscontrollers"), Some(allow)).await.0, 204);
    assert_eq!(
        s.req(&ops, M::PUT, &k(&format!("/namespaces/{c}/ingresscontrollers")), Some(block.clone())).await.0,
        403,
        "namespace policy needs k8s.namespace.manage"
    );
    assert_eq!(s.req(&admin, M::PUT, &k(&format!("/namespaces/{c}/ingresscontrollers")), Some(block)).await.0, 204);
    let (_, v) = s.req(&ops, M::GET, &k(&format!("/namespaces/{c}/ingresscontrollers")), None).await;
    assert_eq!(find(&v).unwrap()["Availability"], false);
    assert_eq!(find(&s.req(&admin, M::GET, &k("/ingresscontrollers"), None).await.1).unwrap()["Availability"], true);
    assert_eq!(s.req(&ops, M::POST, &k(&format!("/namespaces/{c}/ingresses")), Some(ing.clone())).await.0, 403);
    let (st, v) = s.req(&admin, M::POST, &k(&format!("/namespaces/{c}/ingresses")), Some(ing)).await;
    assert_eq!(st, 204, "administrators are not bound by the policy: {v}");
    let (_, v) = s.req(&admin, M::GET, &k(&format!("/namespaces/{c}/ingresscontrollers")), None).await;
    assert_eq!(find(&v).unwrap()["Used"], true);
    assert_eq!(s.req(&ops, M::GET, &k("/namespaces/crane-kc-zz/ingresscontrollers"), None).await.0, 403);

    // A workload with requests and limits.
    let deploy = json!({
        "apiVersion": "apps/v1", "kind": "Deployment", "metadata": {"name": "web"},
        "spec": {"replicas": 1, "selector": {"matchLabels": {"app": "web"}},
            "template": {"metadata": {"labels": {"app": "web"}}, "spec": {
                "containers": [{"name": "web", "image": "rancher/mirrored-pause:3.6",
                    "resources": {"requests": {"cpu": "100m", "memory": "32Mi"}, "limits": {"cpu": "200m", "memory": "64Mi"}}}]}}}
    });
    let (st, v) =
        s.req(&admin, M::POST, &raw(&format!("/apis/apps/v1/namespaces/{c}/deployments")), Some(deploy)).await;
    assert_eq!(st, 201, "{v}");
    let pods_running = || async {
        let (_, p) = s.req(&admin, M::GET, &k(&format!("/namespaces/{c}/pods")), None).await;
        p["items"].as_array().is_some_and(|i| i.iter().any(|p| p["status"]["phase"] == "Running"))
    };
    assert!(eventually(pods_running).await, "the pod runs");
    let (st, r) = s.req(&ops, M::GET, &k("/metrics/applications_resources"), None).await;
    assert_eq!(st, 200, "{r}");
    assert_eq!(
        (r["CpuRequest"].as_f64(), r["CpuLimit"].as_f64(), r["MemoryRequest"].as_i64(), r["MemoryLimit"].as_i64()),
        (Some(0.1), Some(0.2), Some(32 << 20), Some(64 << 20)),
        "the restricted user only counts its namespaces"
    );
    let (_, all) = s.req(&admin, M::GET, &k("/metrics/applications_resources"), None).await;
    assert!(all["CpuRequest"].as_f64().unwrap() >= 0.1, "{all}");
    let (_, nodes) = s.req(&admin, M::GET, &k("/nodes"), None).await;
    let node = nodes[0]["metadata"]["name"].as_str().unwrap().to_owned();
    // One node: the node's sum equals the total once pods evicted by the drain test
    // (pending, not yet on a node) are scheduled again.
    let same = || async {
        let (_, all) = s.req(&admin, M::GET, &k("/metrics/applications_resources"), None).await;
        let (_, on) = s.req(&admin, M::GET, &k(&format!("/metrics/applications_resources?node={node}")), None).await;
        on == all
    };
    assert!(eventually(same).await, "the node's sum matches the total");
    let (_, none) = s.req(&admin, M::GET, &k("/metrics/applications_resources?node=crane-kc-none"), None).await;
    assert_eq!(none["CpuRequest"].as_f64(), Some(0.0), "{none}");

    // Describe.
    let d = |q: &str| k(&format!("/describe?{q}"));
    let (st, v) = s.req(&admin, M::GET, &d(&format!("kind=Deployment&name=web&namespace={c}")), None).await;
    assert_eq!(st, 200, "{v}");
    let text = v["describe"].as_str().unwrap();
    assert!(text.contains("Name:                 web") && text.contains("1 desired"), "{text}");
    assert!(text.contains("Events:"), "{text}");
    let secret = json!({"Name": "creds", "Data": {"token": "very-secret-value"}});
    assert_eq!(s.req(&admin, M::POST, &k(&format!("/namespaces/{c}/secrets")), Some(secret)).await.0, 200);
    let (_, v) = s.req(&admin, M::GET, &d(&format!("kind=secret&name=creds&namespace={c}")), None).await;
    let text = v["describe"].as_str().unwrap();
    assert!(text.contains("token:  17 bytes") && !text.contains("very-secret"), "{text}");
    let (_, v) = s.req(&admin, M::GET, &d(&format!("kind=Node&name={node}")), None).await;
    assert!(v["describe"].as_str().unwrap().contains("Kubelet Version"), "{v}");
    let (st, v) = s.req(&ops, M::GET, &d(&format!("kind=Namespace&name={c}")), None).await;
    assert_eq!(st, 200, "{v}");
    let (_, pods) = s.req(&admin, M::GET, &k(&format!("/namespaces/{c}/pods")), None).await;
    let pod = pods["items"][0]["metadata"]["name"].as_str().unwrap().to_owned();
    let (_, v) = s.req(&ops, M::GET, &d(&format!("kind=Pod&name={pod}&namespace={c}")), None).await;
    assert!(v["describe"].as_str().unwrap().contains("Controlled By:        ReplicaSet/"), "{v}");
    assert_eq!(s.req(&admin, M::GET, &d("kind=Widget&name=x"), None).await.0, 400);
    assert_eq!(s.req(&ops, M::GET, &d("kind=Pod&name=x&namespace=kube-system"), None).await.0, 403);
    assert_eq!(s.req(&admin, M::GET, &d(&format!("kind=Pod&name=nope&namespace={c}")), None).await.0, 404);

    // Manifest dry run: nothing is created.
    let manifest = "apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: dry\ndata:\n  a: b\n---\napiVersion: apps/v1\nkind: Deployment\nmetadata:\n  name: broken\nspec:\n  template: {}\n---\napiVersion: crane.test/v1\nkind: Nope\nmetadata:\n  name: x\n";
    let (st, v) =
        s.req(&ops, M::POST, &k("/manifests/dry_run"), Some(json!({"Manifest": manifest, "Namespace": c}))).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["valid"], false);
    let r = v["results"].as_array().unwrap();
    assert_eq!((r[0]["valid"].as_bool(), r[0]["namespace"].as_str()), (Some(true), Some(c)), "{v}");
    assert_eq!(r[1]["valid"], false);
    assert!(r[1]["error"].as_str().unwrap().contains("selector"), "{v}");
    assert_eq!(r[2]["valid"], false);
    assert_eq!(s.req(&admin, M::GET, &k(&format!("/namespaces/{c}/configmaps/dry")), None).await.0, 404);
    let ns_obj = "apiVersion: v1\nkind: Namespace\nmetadata:\n  name: crane-kc-dry\n";
    let (_, v) =
        s.req(&ops, M::POST, &k("/manifests/dry_run"), Some(json!({"manifest": ns_obj, "namespace": c}))).await;
    assert!(v["results"][0]["error"].as_str().unwrap().contains("cluster-scoped"), "{v}");
    let (_, v) = s.req(&admin, M::POST, &k("/manifests/dry_run"), Some(json!({"manifest": ns_obj}))).await;
    assert_eq!(v["valid"], true, "{v}");
    assert_eq!(s.req(&admin, M::POST, &k("/manifests/dry_run"), Some(json!({"manifest": ""}))).await.0, 400);
    // The reference payload: several manifests, documents numbered across them, a
    // malformed document reported on its own, a foreign namespace rejected.
    let cm = |name: &str, ns: &str| {
        format!("apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: {name}\n  namespace: {ns}\n")
    };
    let manifests =
        json!([format!("---\n{}---\n{}", cm("dry-a", c), cm("dry-b", "crane-kc-elsewhere")), "kind: [broken",]);
    let (st, v) =
        s.req(&ops, M::POST, &k("/manifests/dry_run"), Some(json!({"manifests": manifests, "namespace": c}))).await;
    assert_eq!(st, 200, "{v}");
    let r = v["results"].as_array().unwrap();
    let row = |i: usize| (r[i]["documentIndex"].as_u64(), r[i]["name"].as_str(), r[i]["status"].as_str());
    assert_eq!(row(0), (Some(0), Some("dry-a"), Some("pass")), "{v}");
    assert_eq!(row(1), (Some(1), Some("dry-b"), Some("fail")), "{v}");
    assert!(r[1]["message"].as_str().unwrap().contains("declares namespace"), "{v}");
    assert_eq!(row(2), (Some(2), Some(""), Some("fail")), "{v}");
    assert_eq!((r[0]["message"].as_str(), v["valid"].as_bool()), (Some(""), Some(false)));

    // Storage: an expandable class with a statically bound volume, and a fixed class.
    let sc = |name: &str, expand: bool| {
        json!({"apiVersion": "storage.k8s.io/v1", "kind": "StorageClass", "metadata": {"name": name},
            "provisioner": "kubernetes.io/no-provisioner", "allowVolumeExpansion": expand, "volumeBindingMode": "Immediate"})
    };
    for (n, e) in [("crane-kc-expand", true), ("crane-kc-fixed", false)] {
        let (st, v) = s.req(&admin, M::POST, &raw("/apis/storage.k8s.io/v1/storageclasses"), Some(sc(n, e))).await;
        assert_eq!(st, 201, "{v}");
    }
    let pv = json!({"apiVersion": "v1", "kind": "PersistentVolume", "metadata": {"name": "crane-kc-pv"},
        "spec": {"capacity": {"storage": "2Gi"}, "accessModes": ["ReadWriteOnce"], "storageClassName": "crane-kc-expand",
            "persistentVolumeReclaimPolicy": "Retain", "hostPath": {"path": "/tmp/crane-kc-pv"}}});
    let (st, v) = s.req(&admin, M::POST, &raw("/api/v1/persistentvolumes"), Some(pv)).await;
    assert_eq!(st, 201, "{v}");
    let pvc = |name: &str, class: &str, volume: Option<&str>| {
        json!({"apiVersion": "v1", "kind": "PersistentVolumeClaim", "metadata": {"name": name},
            "spec": {"accessModes": ["ReadWriteOnce"], "storageClassName": class, "volumeName": volume,
                "resources": {"requests": {"storage": "1Gi"}}}})
    };
    let claims = raw(&format!("/api/v1/namespaces/{c}/persistentvolumeclaims"));
    assert_eq!(s.req(&admin, M::POST, &claims, Some(pvc("grow", "crane-kc-expand", Some("crane-kc-pv")))).await.0, 201);
    assert_eq!(s.req(&admin, M::POST, &claims, Some(pvc("fixed", "crane-kc-fixed", None))).await.0, 201);
    let bound = || async {
        let (_, p) =
            s.req(&admin, M::GET, &raw(&format!("/api/v1/namespaces/{c}/persistentvolumeclaims/grow")), None).await;
        p["status"]["phase"] == "Bound"
    };
    assert!(eventually(bound).await, "the claim binds");
    let resize = |n: &str| k(&format!("/namespaces/{c}/persistent_volume_claims/{n}/resize"));
    assert_eq!(s.req(&ops, M::PUT, &resize("grow"), Some(json!({"size": "512Mi"}))).await.0, 400, "shrink");
    let (st, v) = s.req(&ops, M::PUT, &resize("fixed"), Some(json!({"Size": "2Gi"}))).await;
    assert_eq!(st, 400, "class without expansion: {v}");
    let (st, v) = s.req(&ops, M::PUT, &resize("grow"), Some(json!({"size": "2Gi"}))).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["spec"]["resources"]["requests"]["storage"], "2Gi");
    // The reference's form: name and namespace in the body, 204.
    let bulk = k("/persistent_volume_claims/resize");
    let (st, v) = s.req(&ops, M::PUT, &bulk, Some(json!({"name": "grow", "namespace": c, "newSize": "3Gi"}))).await;
    assert_eq!(st, 204, "{v}");
    let (_, p) =
        s.req(&admin, M::GET, &raw(&format!("/api/v1/namespaces/{c}/persistentvolumeclaims/grow")), None).await;
    assert_eq!(p["spec"]["resources"]["requests"]["storage"], "3Gi");
    let wrong = json!({"name": "grow", "namespace": "kube-system", "newSize": "4Gi"});
    assert_eq!(s.req(&ops, M::PUT, &bulk, Some(wrong)).await.0, 403, "namespace outside the user's access");
    let (_, pv) = s.req(&admin, M::GET, &k("/persistent_volumes/crane-kc-pv"), None).await;
    assert_eq!(
        (&pv["name"], &pv["humanReadableAccessModes"]),
        (&json!("crane-kc-pv"), &json!(["ReadWriteOnce"])),
        "{pv}"
    );
    assert_eq!(s.req(&ops, M::GET, &k("/persistent_volumes/crane-kc-pv"), None).await.0, 403);

    let reclaim = k("/persistent_volumes/crane-kc-pv/reclaim_policy");
    assert_eq!(s.req(&ops, M::PUT, &reclaim, Some(json!({"reclaimPolicy": "Delete"}))).await.0, 403);
    assert_eq!(s.req(&admin, M::PUT, &reclaim, Some(json!({"reclaimPolicy": "Sometimes"}))).await.0, 400);
    let (st, v) = s.req(&admin, M::PUT, &reclaim, Some(json!({"ReclaimPolicy": "delete"}))).await;
    assert_eq!((st, v["spec"]["persistentVolumeReclaimPolicy"].as_str()), (200, Some("Delete")), "{v}");
    s.req(&admin, M::PUT, &reclaim, Some(json!({"reclaimPolicy": "Retain"}))).await;
    let by_body = k("/persistent_volumes/reclaim_policy");
    let body = json!({"name": "crane-kc-pv", "reclaimPolicy": "Delete"});
    assert_eq!(s.req(&ops, M::PUT, &by_body, Some(body.clone())).await.0, 403);
    assert_eq!(s.req(&admin, M::PUT, &by_body, Some(body)).await.0, 204);
    let (_, pv) = s.req(&admin, M::GET, &k("/persistent_volumes/crane-kc-pv"), None).await;
    assert_eq!(pv["persistentVolumeReclaimPolicy"], "Delete");
    s.req(&admin, M::PUT, &by_body, Some(json!({"name": "crane-kc-pv", "reclaimPolicy": "Retain"}))).await;

    let (_, classes) = s.req(&admin, M::GET, &k("/storage_classes"), None).await;
    let default_before: Vec<String> = classes
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["isDefault"] == true)
        .filter_map(|c| c["name"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(s.req(&ops, M::PUT, &k("/storage_classes/crane-kc-expand/default"), None).await.0, 403);
    assert_eq!(s.req(&admin, M::PUT, &k("/storage_classes/crane-kc-expand/default"), None).await.0, 204);
    let (_, classes) = s.req(&admin, M::GET, &k("/storage_classes"), None).await;
    let defaults: Vec<&str> = classes
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["isDefault"] == true)
        .filter_map(|c| c["name"].as_str())
        .collect();
    assert_eq!(defaults, ["crane-kc-expand"]);
    assert_eq!(s.req(&admin, M::PUT, &k("/storage_classes/crane-kc-missing/default"), None).await.0, 404);
    for d in &default_before {
        assert_eq!(s.req(&admin, M::PUT, &k(&format!("/storage_classes/{d}/default")), None).await.0, 204);
    }

    // Service account image pull secrets.
    let sa = k(&format!("/namespaces/{c}/service_accounts/default"));
    assert_eq!(s.req(&ops, M::GET, &format!("{sa}/image_pull_secrets"), None).await.1, json!([]));
    let (st, v) = s.req(&ops, M::PUT, &format!("{sa}/image_pull_secrets"), Some(json!(["regcred", "other"]))).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["imagePullSecrets"], json!([{"name": "regcred"}, {"name": "other"}]));
    assert_eq!(s.req(&ops, M::GET, &format!("{sa}/image_pull_secrets"), None).await.1, json!(["regcred", "other"]));
    let (st, _) = s
        .req(
            &ops,
            M::PUT,
            &format!("{sa}/image_pull_secrets"),
            Some(json!({"imagePullSecrets": [{"name": "regcred"}]})),
        )
        .await;
    assert_eq!(st, 200);
    assert_eq!(s.req(&ops, M::GET, &sa, None).await.1["imagePullSecrets"], json!([{"name": "regcred"}]));
    let (st, _) =
        s.req(&ops, M::PUT, &format!("{sa}/image_pull_secrets"), Some(json!({"secretNames": ["other"]}))).await;
    assert_eq!(st, 200, "the reference payload");
    assert_eq!(s.req(&ops, M::GET, &format!("{sa}/image_pull_secrets"), None).await.1, json!(["other"]));
    let other_ns = k("/namespaces/kube-system/service_accounts/default/image_pull_secrets");
    assert_eq!(s.req(&ops, M::PUT, &other_ns, Some(json!([]))).await.0, 403);

    // Kubernetes stack from a manifest URL served locally.
    let files = axum::Router::new()
        .route(
            "/m.yaml",
            axum::routing::get(|| async {
                "apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: from-url\ndata:\n  a: b\n"
            }),
        )
        .route("/junk", axum::routing::get(|| async { "<html>not a manifest</html>" }))
        .route("/big", axum::routing::get(|| async { "#".repeat(6 << 20) }));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let files_base = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    tokio::spawn(async move { axum::serve(l, files).await.unwrap() });
    let create = format!("/api/stacks/create/kubernetes/url?endpointId={id}");
    let body = |url: String| json!({"StackName": "fromurl", "Namespace": c, "ManifestURL": url});
    assert_eq!(s.req(&ops, M::POST, &create, Some(body(format!("{files_base}/junk")))).await.0, 400);
    assert_eq!(s.req(&ops, M::POST, &create, Some(body(format!("{files_base}/big")))).await.0, 400);
    assert_eq!(s.req(&ops, M::POST, &create, Some(body(format!("{files_base}/missing")))).await.0, 400);
    assert_eq!(s.req(&ops, M::POST, &create, Some(body("file:///etc/passwd".into()))).await.0, 400);
    let mut compose = body(format!("{files_base}/m.yaml"));
    compose["ComposeFormat"] = json!(true);
    assert_eq!(s.req(&ops, M::POST, &create, Some(compose)).await.0, 400);
    let (st, stack) = s.req(&ops, M::POST, &create, Some(body(format!("{files_base}/m.yaml")))).await;
    assert_eq!(st, 200, "{stack}");
    assert_eq!(
        (stack["Name"].as_str(), stack["Type"].as_i64(), stack["Namespace"].as_str()),
        (Some("fromurl"), Some(3), Some(c))
    );
    let (_, cm) = s.req(&admin, M::GET, &k(&format!("/namespaces/{c}/configmaps/from-url")), None).await;
    assert_eq!(cm["Data"]["a"], "b");
    let (_, file) = s.req(&ops, M::GET, &format!("/api/stacks/{}/file", stack["Id"]), None).await;
    assert!(file["StackFileContent"].as_str().unwrap().contains("from-url"));
    let (st, _) = s.req(&ops, M::DELETE, &format!("/api/stacks/{}?endpointId={id}", stack["Id"]), None).await;
    assert_eq!(st, 204);

    // Clean up.
    assert_eq!(
        s.req(&admin, M::POST, &k("/persistent_volume_claims/delete"), Some(json!({c: ["grow", "fixed"]}))).await.0,
        204
    );
    assert_eq!(s.req(&ops, M::POST, &k("/persistent_volumes/delete"), Some(json!(["crane-kc-pv"]))).await.0, 403);
    let (st, v) = s
        .req(&admin, M::POST, &k("/persistent_volumes/delete"), Some(json!(["crane-kc-pv", "crane-kc-missing"])))
        .await;
    assert_eq!(st, 204, "{v}");
    let sc_delete = k("/storage_classes/delete");
    assert_eq!(s.req(&ops, M::POST, &sc_delete, Some(json!(["crane-kc-fixed"]))).await.0, 403);
    let names = json!(["crane-kc-expand", "crane-kc-fixed", "crane-kc-none"]);
    assert_eq!(s.req(&admin, M::POST, &sc_delete, Some(names)).await.0, 204);
    assert_eq!(s.req(&admin, M::GET, &k("/storage_classes/crane-kc-fixed"), None).await.0, 404);
    s.req(&admin, M::DELETE, &raw("/apis/networking.k8s.io/v1/ingressclasses/crane-kc-nginx"), None).await;
    let (st, v) = s.req(&admin, M::DELETE, &k("/namespaces"), Some(json!([c]))).await;
    assert_eq!(st, 200, "{v}");
    // The other test drains the node: let the namespace go first.
    let gone = || async { s.req(&admin, M::GET, &k(&format!("/namespaces/{c}")), None).await.0 == 404 };
    assert!(eventually(gone).await, "namespace {c} is deleted");
}

#[tokio::test]
#[ignore = "needs CRANE_TEST_KUBECONFIG pointing at a throwaway cluster"]
async fn rbac_objects_are_deleted() {
    if std::env::var_os("CRANE_TEST_KUBECONFIG").is_none() {
        eprintln!("CRANE_TEST_KUBECONFIG not set; skipping");
        return;
    }
    use Method as M;
    let _turn = CLUSTER.lock().await;
    let (s, _dir, admin, id) = start().await;
    let k = |p: &str| format!("/api/kubernetes/{id}{p}");
    let raw = |p: &str| format!("/api/endpoints/{id}/kubernetes{p}");
    let d = "crane-kc-d";
    let rbac = "/apis/rbac.authorization.k8s.io/v1";
    let rule = json!([{"apiGroups": [""], "resources": ["pods"], "verbs": ["get"]}]);

    let (st, v) = s.req(&admin, M::POST, &k("/namespaces"), Some(json!({"name": d}))).await;
    assert_eq!(st, 200, "{v}");
    let created = [
        (format!("/api/v1/namespaces/{d}/serviceaccounts"), json!({"metadata": {"name": "crane-kc-sa"}})),
        (format!("{rbac}/namespaces/{d}/roles"), json!({"metadata": {"name": "crane-kc-role"}, "rules": rule})),
        (
            format!("{rbac}/namespaces/{d}/rolebindings"),
            json!({"metadata": {"name": "crane-kc-rb"},
                   "roleRef": {"apiGroup": "rbac.authorization.k8s.io", "kind": "Role", "name": "crane-kc-role"},
                   "subjects": [{"kind": "ServiceAccount", "name": "crane-kc-sa", "namespace": d}]}),
        ),
        (format!("{rbac}/clusterroles"), json!({"metadata": {"name": "crane-kc-del-cr"}, "rules": rule})),
        (
            format!("{rbac}/clusterrolebindings"),
            json!({"metadata": {"name": "crane-kc-del-crb"},
                   "roleRef": {"apiGroup": "rbac.authorization.k8s.io", "kind": "ClusterRole", "name": "crane-kc-del-cr"},
                   "subjects": [{"kind": "ServiceAccount", "name": "crane-kc-sa", "namespace": d}]}),
        ),
    ];
    for (path, body) in &created {
        let (st, v) = s.req(&admin, M::POST, &raw(path), Some(body.clone())).await;
        assert_eq!(st, 201, "{path}: {v}");
    }
    let exists = |path: String| {
        let (s, admin) = (&s, &admin);
        async move { s.req(admin, M::GET, &raw(&path), None).await.0 == 200 }
    };
    let objects = [
        format!("/api/v1/namespaces/{d}/serviceaccounts/crane-kc-sa"),
        format!("{rbac}/namespaces/{d}/roles/crane-kc-role"),
        format!("{rbac}/namespaces/{d}/rolebindings/crane-kc-rb"),
        format!("{rbac}/clusterroles/crane-kc-del-cr"),
        format!("{rbac}/clusterrolebindings/crane-kc-del-crb"),
    ];
    for o in &objects {
        assert!(exists(o.clone()).await, "{o} was created");
    }

    // A standard user granted the namespace may not delete (environment.manage).
    let (_, u) = s
        .req(&admin, M::POST, "/api/users", Some(json!({"Username": "rb", "Password": "rb-password-123", "Role": 2})))
        .await;
    let uid = u["Id"].as_i64().unwrap();
    s.req(
        &admin,
        M::POST,
        "/api/crane/role-bindings",
        Some(json!({"subject": {"kind": "user", "id": uid}, "scope": {"kind": "environment", "id": id}, "role": "standard_user"})),
    )
    .await;
    s.req(
        &admin,
        M::PUT,
        &format!("/api/crane/environments/{id}/namespaces/{d}/access"),
        Some(json!({"users": [uid]})),
    )
    .await;
    let user = s.login("rb", "rb-password-123").await;
    let deletes = [
        ("/role_bindings/delete", json!({d: ["crane-kc-rb"]})),
        ("/roles/delete", json!({d: ["crane-kc-role"]})),
        ("/service_accounts/delete", json!({d: ["crane-kc-sa"]})),
        ("/cluster_role_bindings/delete", json!(["crane-kc-del-crb"])),
        ("/cluster_roles/delete", json!(["crane-kc-del-cr"])),
    ];
    for (path, body) in &deletes {
        assert_eq!(s.req(&user, M::POST, &k(path), Some(body.clone())).await.0, 403, "{path} as a standard user");
    }
    for o in &objects {
        assert!(exists(o.clone()).await, "{o} survives a refused delete");
    }
    // Invalid names are refused before anything is deleted.
    assert_eq!(s.req(&admin, M::POST, &k("/cluster_roles/delete"), Some(json!(["Bad/Name"]))).await.0, 400);

    // Administrators delete; names that do not exist are ignored, so a repeat succeeds.
    for _ in 0..2 {
        for (path, body) in &deletes {
            let (st, v) = s.req(&admin, M::POST, &k(path), Some(body.clone())).await;
            assert_eq!(st, 204, "{path}: {v}");
        }
    }
    for o in &objects {
        let gone = || async { !exists(o.clone()).await };
        assert!(eventually(gone).await, "{o} is deleted");
    }

    let (st, v) = s.req(&admin, M::DELETE, &k("/namespaces"), Some(json!([d]))).await;
    assert_eq!(st, 200, "{v}");
    let gone = || async { s.req(&admin, M::GET, &k(&format!("/namespaces/{d}")), None).await.0 == 404 };
    assert!(eventually(gone).await, "namespace {d} is deleted");
}

#[tokio::test]
#[ignore = "needs CRANE_TEST_KUBECONFIG pointing at a throwaway cluster"]
async fn deployment_and_claim_writes() {
    if std::env::var_os("CRANE_TEST_KUBECONFIG").is_none() {
        eprintln!("CRANE_TEST_KUBECONFIG not set; skipping");
        return;
    }
    use Method as M;
    let _turn = CLUSTER.lock().await;
    let (s, _dir, admin, id) = start().await;
    let k = |p: &str| format!("/api/kubernetes/{id}{p}");
    let raw = |p: &str| format!("/api/endpoints/{id}/kubernetes{p}");
    let w = "crane-kc-w";
    assert_eq!(s.req(&admin, M::POST, &k("/namespaces"), Some(json!({"name": w}))).await.0, 200);
    let deps = k(&format!("/namespaces/{w}/deployments"));
    let one = format!("{deps}/api");

    // Claim creation: defaults, validation, conflict.
    let claims = k(&format!("/namespaces/{w}/persistent_volume_claims"));
    let claim = json!({"name": "files", "storage": "1Gi", "labels": {"Team": "a"}});
    let (st, c) = s.req(&admin, M::POST, &claims, Some(claim.clone())).await;
    assert_eq!(st, 200, "{c}");
    assert_eq!(
        (&c["name"], &c["accessModes"], &c["storageRequest"]),
        (&json!("files"), &json!(["ReadWriteOnce"]), &json!("1Gi"))
    );
    assert_eq!(c["labels"]["Team"], "a", "label keys keep their case");
    assert_eq!(s.req(&admin, M::POST, &claims, Some(claim)).await.0, 409);
    assert_eq!(s.req(&admin, M::POST, &claims, Some(json!({"name": "x", "storage": "lots"}))).await.0, 400);
    let bad_mode = json!({"name": "x", "storage": "1Gi", "accessModes": ["Sometimes"]});
    assert_eq!(s.req(&admin, M::POST, &claims, Some(bad_mode)).await.0, 400);

    // Creation from the form model.
    let body = json!({
        "name": "api", "replicas": 2, "labels": {"tier": "backend"},
        "pod": {"labels": {"app": "api", "Role": "web"}, "annotations": {"note": "x"},
            "volumes": [{"name": "files", "claimName": "files"}],
            "containers": [{"name": "main", "image": "rancher/mirrored-pause:3.6", "imagePullPolicy": "IfNotPresent",
                "command": ["/pause"], "workingDir": "/",
                "env": [{"name": "MODE", "value": "prod"}, {"name": "TOKEN", "secretRef": {"name": "creds", "key": "token"}}],
                "envFromSecrets": ["more"], "ports": [{"name": "http", "containerPort": 8080}],
                "resources": {"limits": {"cpu": "200m", "memory": "64Mi"}, "requests": {"cpu": "100m"}},
                "volumeMounts": [{"name": "files", "mountPath": "/data", "readOnly": true}]}]}});
    let (st, d) = s.req(&admin, M::POST, &deps, Some(body.clone())).await;
    assert_eq!(st, 200, "{d}");
    assert_eq!(d["spec"]["selector"]["matchLabels"], json!({"app": "api", "Role": "web"}));
    let c0 = &d["spec"]["template"]["spec"]["containers"][0];
    assert_eq!((&c0["ports"][0]["protocol"], &c0["resources"]["limits"]["cpu"]), (&json!("TCP"), &json!("200m")));
    assert_eq!(c0["env"][1]["valueFrom"]["secretKeyRef"], json!({"name": "creds", "key": "token"}));
    assert_eq!(c0["envFrom"], json!([{"secretRef": {"name": "more"}}]));
    assert_eq!(d["spec"]["template"]["spec"]["volumes"][0]["persistentVolumeClaim"]["claimName"], "files");
    assert_eq!(s.req(&admin, M::POST, &deps, Some(body)).await.0, 409);
    let no_image = json!({"name": "x", "pod": {"containers": [{"name": "c"}]}});
    assert_eq!(s.req(&admin, M::POST, &deps, Some(no_image)).await.0, 400);
    assert_eq!(s.req(&admin, M::POST, &deps, Some(json!({"name": "x"}))).await.0, 400, "no containers");
    let bad_q = json!({"name": "x", "pod": {"containers": [{"name": "c", "image": "i", "resources": {"limits": {"cpu": "fast"}}}]}});
    assert_eq!(s.req(&admin, M::POST, &deps, Some(bad_q)).await.0, 400);

    // Something the forms do not model, set behind their back: kept by an update.
    let live = raw(&format!("/apis/apps/v1/namespaces/{w}/deployments/api"));
    let (_, mut obj) = s.req(&admin, M::GET, &live, None).await;
    obj["metadata"].as_object_mut().unwrap().remove("resourceVersion");
    obj["spec"]["strategy"] = json!({"type": "Recreate"});
    obj["spec"]["template"]["spec"]["containers"][0]["readinessProbe"] = json!({"tcpSocket": {"port": 8080}});
    let (st, v) = s.req(&admin, M::PUT, &live, Some(obj)).await;
    assert_eq!(st, 200, "{v}");
    let update = json!({"replicas": 1, "pod": {"labels": {"extra": "yes"},
        "containers": [{"name": "main", "image": "rancher/mirrored-pause:3.6", "env": [{"name": "MODE", "value": "dev"}]},
                       {"name": "side", "image": "rancher/mirrored-pause:3.6"}]}});
    let (st, d) = s.req(&admin, M::PUT, &one, Some(update)).await;
    assert_eq!(st, 200, "{d}");
    assert_eq!((&d["spec"]["replicas"], &d["spec"]["strategy"]["type"]), (&json!(1), &json!("Recreate")));
    assert_eq!(d["metadata"]["labels"]["tier"], "backend", "labels left out are kept");
    assert_eq!(d["spec"]["template"]["metadata"]["labels"], json!({"app": "api", "Role": "web", "extra": "yes"}));
    let cs = d["spec"]["template"]["spec"]["containers"].as_array().unwrap();
    assert_eq!(cs.len(), 2);
    assert_eq!(cs[0]["env"], json!([{"name": "MODE", "value": "dev"}]));
    assert_eq!(cs[0]["readinessProbe"]["tcpSocket"]["port"], 8080, "unmodelled container fields are kept");
    assert_eq!(cs[0]["volumeMounts"][0]["mountPath"], "/data", "unnamed fields keep their live value");
    assert_eq!(s.req(&admin, M::PUT, &one, Some(json!({"name": "other"}))).await.0, 400);
    assert_eq!(s.req(&admin, M::PUT, &format!("{deps}/missing"), Some(json!({"replicas": 1}))).await.0, 404);

    // Annotations: merged, pod annotations roll the pods.
    let patch =
        json!({"annotations": {"Owner": "ops"}, "podAnnotations": {"kubectl.kubernetes.io/restartedAt": "now"}});
    let (st, d) = s.req(&admin, M::PATCH, &one, Some(patch)).await;
    assert_eq!(st, 200, "{d}");
    assert_eq!(d["metadata"]["annotations"]["Owner"], "ops");
    let pod_ann = &d["spec"]["template"]["metadata"]["annotations"];
    assert_eq!((&pod_ann["note"], &pod_ann["kubectl.kubernetes.io/restartedAt"]), (&json!("x"), &json!("now")));
    assert_eq!(s.req(&admin, M::PATCH, &one, Some(json!({}))).await.0, 400);
    assert_eq!(s.req(&admin, M::PATCH, &one, Some(json!({"annotations": {"bad key!": "x"}}))).await.0, 400);

    // Rollback with the reference's body.
    let rolled =
        || async { s.req(&admin, M::POST, &format!("{one}/rollback"), Some(json!({"revision": 0}))).await.0 == 200 };
    assert!(eventually(rolled).await, "rolls back once the controller recorded the revisions");
    assert_eq!(s.req(&admin, M::POST, &format!("{one}/rollback"), Some(json!({"revision": "x"}))).await.0, 400);

    let (st, v) = s.req(&admin, M::DELETE, &k("/namespaces"), Some(json!([w]))).await;
    assert_eq!(st, 200, "{v}");
}
