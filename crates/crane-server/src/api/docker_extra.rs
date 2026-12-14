//! Compatible Docker helpers outside the raw proxy: `/api/docker/{id}/dashboard` and
//! container recreate.

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use crane_core::ownership::kind;
use crane_core::rbac::Permission;
use crane_docker::engine::{EngineAddr, EngineClient};
use http_body_util::BodyExt;
use serde_json::{Value, json};

use super::auth::Auth;
use super::environments::access;
use super::error::{ApiError, ApiResult};
use super::ownership as own;
use crate::state::AppState;

/// One JSON call to the engine; non-2xx (except 304) becomes 502 with the engine's message.
pub(crate) async fn engine_call(
    client: &EngineClient<Body>,
    addr: &EngineAddr,
    method: &str,
    path: String,
    body: Option<Value>,
    registry_auth: Option<String>,
) -> ApiResult<Value> {
    let mut req = axum::http::Request::builder().method(method).uri(path);
    if let Some(h) = registry_auth {
        req = req.header("x-registry-auth", h);
    }
    let body = match body {
        Some(b) => {
            req = req.header("content-type", "application/json");
            Body::from(serde_json::to_vec(&b).map_err(ApiError::internal)?)
        }
        None => Body::empty(),
    };
    let req = req.body(body).map_err(ApiError::internal)?;
    let res = crane_docker::proxy::forward(client, addr, req)
        .await
        .map_err(|e| ApiError::new(StatusCode::BAD_GATEWAY, "Docker request failed", format!("{e:?}")))?;
    let status = res.status();
    let bytes = res.into_body().collect().await.map(|c| c.to_bytes()).unwrap_or_default();
    if !status.is_success() && status != StatusCode::NOT_MODIFIED {
        let msg = serde_json::from_slice::<Value>(&bytes)
            .ok()
            .and_then(|v| v["message"].as_str().map(str::to_owned))
            .unwrap_or_else(|| String::from_utf8_lossy(&bytes).into_owned());
        let code = if status == StatusCode::NOT_FOUND { StatusCode::NOT_FOUND } else { StatusCode::BAD_GATEWAY };
        return Err(ApiError::new(code, "Docker request failed", msg));
    }
    Ok(serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null))
}

/// What to force-update: the service, whether to pull its image again, an optional new
/// tag and an explicit registry for the credentials (0: by image host).
pub(crate) struct ForceUpdate<'a> {
    pub service: &'a str,
    pub pull: bool,
    pub tag: Option<&'a str>,
    pub registry_id: i64,
}

/// Forces a Swarm service to redeploy its tasks (`ForceUpdate` + 1), optionally with a
/// new image tag and re-resolving the image (pull). Returns the engine's answer.
pub(crate) async fn force_update_service(
    state: &AppState,
    env: &crane_core::model::Environment,
    who: super::registries::RegistryUser<'_>,
    f: ForceUpdate<'_>,
) -> ApiResult<Value> {
    let ForceUpdate { service, pull, tag, registry_id } = f;
    let (client, addr) = state.engine(env).await.map_err(|e| ApiError::bad_request(e.to_string()))?;
    let (client, addr) = (&client, &addr);
    let enc = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
    let svc = engine_call(client, addr, "GET", format!("/services/{}", enc(service)), None, None).await?;
    let version = svc.pointer("/Version/Index").and_then(Value::as_i64).unwrap_or(0);
    let mut spec = svc["Spec"].clone();
    let image =
        spec.pointer("/TaskTemplate/ContainerSpec/Image").and_then(Value::as_str).unwrap_or_default().to_owned();
    let mut new_image = image.clone();
    if pull || tag.is_some() {
        // Drop the pinned digest so the engine resolves the tag again.
        new_image = new_image.split('@').next().unwrap_or_default().to_owned();
    }
    if let Some(t) = tag {
        let slash = new_image.rfind('/').map(|i| i + 1).unwrap_or(0);
        if let Some(colon) = new_image[slash..].find(':') {
            new_image.truncate(slash + colon);
        }
        new_image = format!("{new_image}:{t}");
    }
    if let Some(cs) = spec.pointer_mut("/TaskTemplate/ContainerSpec") {
        cs["Image"] = Value::String(new_image.clone());
    }
    if let Some(tt) = spec.pointer_mut("/TaskTemplate") {
        let n = tt.get("ForceUpdate").and_then(Value::as_i64).unwrap_or(0);
        tt["ForceUpdate"] = json!(n + 1);
    }
    let auth = if registry_id > 0 {
        let r = super::registries::usable(state, env, who)
            .await?
            .into_iter()
            .find(|r| r.id == registry_id)
            .ok_or_else(|| ApiError::forbidden("This registry is not available on this environment"))?;
        state.registry_auth(&r).await.map_err(ApiError::internal)?.map(|a| crane_docker::registry::x_registry_auth(&a))
    } else {
        super::registries::pull_auth(state, env, who, &new_image, None).await?
    };
    engine_call(client, addr, "POST", format!("/services/{}/update?version={version}", enc(service)), Some(spec), auth)
        .await
}

/// `GET /api/docker/{id}/dashboard`: resource counts, filtered by ownership for
/// restricted users like the lists they would get through the proxy.
pub async fn dashboard(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let env = state.store().environment(id).await?;
    if !env.kind.is_docker() {
        return Err(ApiError::bad_request("Not a Docker environment"));
    }
    let acc = access(&state, &auth, &env).await?;
    if !acc.allows(Permission::ResourceRead) {
        return Err(ApiError::forbidden("No access to this environment"));
    }
    let (client, addr) = state.engine(&env).await.map_err(|e| ApiError::bad_request(e.to_string()))?;
    let viewer =
        if acc.ownership_restricted && !acc.admin { Some(own::Viewer::load(&state, &auth, &env).await?) } else { None };
    let list = |path: &'static str, k: i64| {
        let (client, addr, viewer) = (&client, &addr, &viewer);
        async move {
            let v = own::inspect(client, addr, path).await.unwrap_or(Value::Null);
            let items = if k == kind::VOLUME { v.get("Volumes").cloned().unwrap_or(Value::Null) } else { v };
            let mut items = items.as_array().cloned().unwrap_or_default();
            if let Some(viewer) = viewer {
                items.retain(|o| viewer.sees(k, o));
            }
            items
        }
    };
    let containers = list("/containers/json?all=1", kind::CONTAINER).await;
    let volumes = list("/volumes", kind::VOLUME).await;
    let networks = list("/networks", kind::NETWORK).await;
    let images =
        own::inspect(&client, &addr, "/images/json").await.and_then(|v| v.as_array().cloned()).unwrap_or_default();
    let swarm = own::inspect(&client, &addr, "/info")
        .await
        .and_then(|i| i.pointer("/Swarm/ControlAvailable").and_then(Value::as_bool))
        .unwrap_or(false);
    let services = if swarm { list("/services", kind::SERVICE).await.len() } else { 0 };
    let state_of = |c: &Value| c.get("State").and_then(Value::as_str).unwrap_or_default().to_owned();
    let status_has = |c: &Value, s: &str| c.get("Status").and_then(Value::as_str).is_some_and(|x| x.contains(s));
    let running = containers.iter().filter(|c| state_of(c) == "running").count();
    let stacks = state.store().stacks().await?.into_iter().filter(|s| s.environment_id == id).count();
    Ok(Json(json!({
        "containers": {
            "total": containers.len(),
            "running": running,
            "stopped": containers.len() - running,
            "healthy": containers.iter().filter(|c| status_has(c, "(healthy)")).count(),
            "unhealthy": containers.iter().filter(|c| status_has(c, "(unhealthy)")).count(),
        },
        "images": {
            "total": images.len(),
            "size": images.iter().filter_map(|i| i.get("Size").and_then(Value::as_i64)).sum::<i64>(),
        },
        "volumes": volumes.len(),
        "networks": networks.len(),
        "services": services,
        "stacks": stacks,
    })))
}

/// `GET /api/docker/{id}/images?withUsage=true`: the engine's image list, each with
/// `Used` (a container, running or not, uses it) when `withUsage` is set.
pub async fn images(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    Query(q): Query<std::collections::BTreeMap<String, String>>,
) -> ApiResult<Json<Vec<Value>>> {
    let env = state.store().environment(id).await?;
    if !env.kind.is_docker() {
        return Err(ApiError::bad_request("Not a Docker environment"));
    }
    let acc = access(&state, &auth, &env).await?;
    if !acc.allows(Permission::ResourceRead) {
        return Err(ApiError::forbidden("No access to this environment"));
    }
    let (client, addr) = state.engine(&env).await.map_err(|e| ApiError::bad_request(e.to_string()))?;
    let images = own::inspect(&client, &addr, "/images/json")
        .await
        .and_then(|v| v.as_array().cloned())
        .ok_or_else(|| ApiError::new(StatusCode::BAD_GATEWAY, "Unable to list images", ""))?;
    if !q.get("withUsage").is_some_and(|v| v == "true" || v == "1") {
        return Ok(Json(images));
    }
    let containers = own::inspect(&client, &addr, "/containers/json?all=1").await.unwrap_or(Value::Null);
    Ok(Json(with_usage(images, containers.as_array().map(Vec::as_slice).unwrap_or_default())))
}

/// Marks each image `Used` when a container references it by ID.
fn with_usage(images: Vec<Value>, containers: &[Value]) -> Vec<Value> {
    let used: std::collections::HashSet<&str> =
        containers.iter().filter_map(|c| c.get("ImageID").and_then(Value::as_str)).collect();
    images
        .into_iter()
        .map(|mut i| {
            let u = i.get("Id").and_then(Value::as_str).is_some_and(|id| used.contains(id));
            if let Some(o) = i.as_object_mut() {
                o.insert("Used".into(), Value::Bool(u));
            }
            i
        })
        .collect()
}

/// `POST /api/docker/{id}/containers/{containerId}/recreate` with `{"PullImage": bool}`:
/// stops, renames, creates a container with the same configuration (optionally pulling
/// the image first), starts it and removes the old one; on failure the old container is
/// put back.
/// `GET /api/docker/{id}/containers/{container}/gpus`: `{"gpus": "..."}` from the
/// container's GPU device requests: `all`, the device ids comma separated, a count, or
/// empty when it asks for none.
pub async fn gpus(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, cid)): Path<(i64, String)>,
) -> ApiResult<Json<Value>> {
    let env = state.store().environment(id).await?;
    if !env.kind.is_docker() {
        return Err(ApiError::bad_request("Not a Docker environment"));
    }
    let acc = access(&state, &auth, &env).await?;
    if !acc.allows(Permission::ResourceRead) {
        return Err(ApiError::forbidden("Missing permission to read containers"));
    }
    let (client, addr) = state.engine(&env).await.map_err(|e| ApiError::bad_request(e.to_string()))?;
    if acc.ownership_restricted && !acc.admin {
        let viewer = own::Viewer::load(&state, &auth, &env).await?;
        own::check_item(&viewer, &client, &addr, kind::CONTAINER, &cid).await?;
    }
    let c = own::inspect(&client, &addr, &own::inspect_path(kind::CONTAINER, &cid))
        .await
        .ok_or_else(|| ApiError::not_found("No such container"))?;
    Ok(Json(serde_json::json!({"gpus": gpu_text(&c["HostConfig"]["DeviceRequests"])})))
}

/// Summary of the GPU entries of `HostConfig.DeviceRequests`.
fn gpu_text(requests: &Value) -> String {
    let is_gpu = |r: &&Value| {
        r["Capabilities"].as_array().is_some_and(|sets| {
            sets.iter().any(|set| set.as_array().is_some_and(|caps| caps.iter().any(|c| c == "gpu")))
        }) || r["Driver"] == "nvidia"
    };
    let gpus: Vec<&Value> = requests.as_array().map(|a| a.iter().filter(is_gpu).collect()).unwrap_or_default();
    if gpus.iter().any(|r| r["Count"].as_i64() == Some(-1)) {
        return "all".into();
    }
    let ids: Vec<&str> =
        gpus.iter().flat_map(|r| r["DeviceIDs"].as_array().into_iter().flatten()).filter_map(Value::as_str).collect();
    if !ids.is_empty() {
        return ids.join(",");
    }
    let count: i64 = gpus.iter().filter_map(|r| r["Count"].as_i64()).filter(|n| *n > 0).sum();
    if count > 0 { count.to_string() } else { String::new() }
}

pub async fn recreate(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, cid)): Path<(i64, String)>,
    body: axum::body::Bytes,
) -> ApiResult<Json<Value>> {
    let env = state.store().environment(id).await?;
    if !env.kind.is_docker() {
        return Err(ApiError::bad_request("Not a Docker environment"));
    }
    let acc = access(&state, &auth, &env).await?;
    if !acc.allows(Permission::Create) || !acc.allows(Permission::Delete) {
        return Err(ApiError::forbidden("Missing permission to recreate containers"));
    }
    let pull = if body.is_empty() {
        false
    } else {
        let v: Value = crane_compat::input::parse(&body).map_err(|e| ApiError::bad_request(e.to_string()))?;
        v.get("pullimage").and_then(Value::as_bool).unwrap_or(false)
    };
    let (client, addr) = state.engine(&env).await.map_err(|e| ApiError::bad_request(e.to_string()))?;
    let restricted = acc.ownership_restricted && !acc.admin;
    if restricted {
        let viewer = own::Viewer::load(&state, &auth, &env).await?;
        own::check_item(&viewer, &client, &addr, kind::CONTAINER, &cid).await?;
    }
    let old = own::inspect(&client, &addr, &own::inspect_path(kind::CONTAINER, &cid))
        .await
        .ok_or_else(|| ApiError::not_found("No such container"))?;
    let old_id = old["Id"].as_str().unwrap_or_default().to_owned();
    let name = old["Name"].as_str().unwrap_or_default().trim_start_matches('/').to_owned();
    let image = old.pointer("/Config/Image").and_then(Value::as_str).unwrap_or_default().to_owned();
    if super::security::regular(&acc) {
        let (s, _, _) = super::security::settings(&state, id).await?;
        super::security::check_container(&s, &json!({"HostConfig": old["HostConfig"]}))?;
    }

    let call =
        |method: &'static str, path: String, body: Option<Value>| engine_call(&client, &addr, method, path, body, None);
    let enc = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();

    if pull {
        let who = super::registries::RegistryUser::User(&auth);
        let auth_header = super::registries::pull_auth(&state, &env, who, &image, None).await?;
        let mut req = axum::http::Request::post(format!("/images/create?fromImage={}", enc(&image)));
        if let Some(h) = auth_header {
            req = req.header("x-registry-auth", h);
        }
        let res = crane_docker::proxy::forward(&client, &addr, req.body(Body::empty()).map_err(ApiError::internal)?)
            .await
            .map_err(|e| ApiError::new(StatusCode::BAD_GATEWAY, "Pull failed", format!("{e:?}")))?;
        let ok = res.status().is_success();
        let _ = res.into_body().collect().await;
        if !ok {
            return Err(ApiError::new(StatusCode::BAD_GATEWAY, "Pull failed", image));
        }
    }

    let mut config = old["Config"].clone();
    let host = old["HostConfig"].clone();
    // Networks: the first goes into the create call, the others are connected after.
    let nets: Vec<(String, Value)> = old
        .pointer("/NetworkSettings/Networks")
        .and_then(Value::as_object)
        .map(|m| {
            m.iter()
                .map(|(n, v)| {
                    let mut ep = json!({});
                    if let Some(a) = v.get("Aliases").filter(|a| !a.is_null()) {
                        ep["Aliases"] = a.clone();
                    }
                    if let Some(c) = v.get("IPAMConfig").filter(|a| !a.is_null()) {
                        ep["IPAMConfig"] = c.clone();
                    }
                    (n.clone(), ep)
                })
                .collect()
        })
        .unwrap_or_default();
    if let Some(obj) = config.as_object_mut() {
        obj.remove("Hostname");
        obj.insert("HostConfig".into(), host);
        if let Some((n, ep)) = nets.first() {
            obj.insert("NetworkingConfig".into(), json!({"EndpointsConfig": {n: ep}}));
        }
    }

    let was_running = old.pointer("/State/Running").and_then(Value::as_bool).unwrap_or(false);
    let tmp = format!("{name}-old-{}", old_id.chars().take(12).collect::<String>());
    if was_running {
        call("POST", format!("/containers/{}/stop", enc(&old_id)), None).await?;
    }
    call("POST", format!("/containers/{}/rename?name={}", enc(&old_id), enc(&tmp)), None).await?;
    let created = async {
        let c = call("POST", format!("/containers/create?name={}", enc(&name)), Some(config)).await?;
        let new_id = c["Id"].as_str().unwrap_or_default().to_owned();
        for (n, ep) in nets.iter().skip(1) {
            call(
                "POST",
                format!("/networks/{}/connect", enc(n)),
                Some(json!({"Container": new_id, "EndpointConfig": ep})),
            )
            .await?;
        }
        if was_running {
            call("POST", format!("/containers/{}/start", enc(&new_id)), None).await?;
        }
        Ok::<_, ApiError>(new_id)
    }
    .await;
    let new_id = match created {
        Ok(n) => n,
        Err(e) => {
            // Roll back: drop a half-created container, restore the old one.
            let _ = call("DELETE", format!("/containers/{}?force=1", enc(&name)), None).await;
            let _ = call("POST", format!("/containers/{}/rename?name={}", enc(&old_id), enc(&name)), None).await;
            if was_running {
                let _ = call("POST", format!("/containers/{}/start", enc(&old_id)), None).await;
            }
            return Err(e);
        }
    };
    call("DELETE", format!("/containers/{}?force=1", enc(&old_id)), None).await?;
    // Ownership follows the container.
    if let Some(mut rc) = state.store().resource_control_for(kind::CONTAINER, &old_id).await? {
        let old_rc = rc.id;
        rc.resource_id = new_id.clone();
        state.store().create_resource_control(&rc).await?;
        state.store().delete_resource_control(old_rc).await?;
    }
    let new = own::inspect(&client, &addr, &own::inspect_path(kind::CONTAINER, &new_id)).await.unwrap_or(Value::Null);
    Ok(Json(new))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn gpu_requests_are_summarised() {
        let gpu =
            |count: i64, ids: &[&str]| json!({"Count": count, "DeviceIDs": ids, "Capabilities": [["gpu", "utility"]]});
        assert_eq!(super::gpu_text(&json!([gpu(-1, &[])])), "all");
        assert_eq!(super::gpu_text(&json!([gpu(0, &["GPU-1"]), gpu(0, &["GPU-2"])])), "GPU-1,GPU-2");
        assert_eq!(super::gpu_text(&json!([gpu(2, &[])])), "2");
        assert_eq!(super::gpu_text(&json!([{"Driver": "nvidia", "Count": 1}])), "1");
        assert_eq!(super::gpu_text(&json!([{"Count": -1, "Capabilities": [["tpu"]]}])), "", "not a GPU");
        assert_eq!(super::gpu_text(&json!(null)), "");
    }
}
