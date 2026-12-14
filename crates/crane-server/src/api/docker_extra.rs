//! Compatible Docker helpers outside the raw proxy: `/api/docker/{id}/dashboard` and
//! container recreate.

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, State};
use crane_core::ownership::kind;
use crane_core::rbac::Permission;
use serde_json::{Value, json};

use super::auth::Auth;
use super::environments::access;
use super::error::{ApiError, ApiResult};
use super::ownership as own;
use crate::state::AppState;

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

/// `POST /api/docker/{id}/containers/{containerId}/recreate` with `{"PullImage": bool}`:
/// stops, renames, creates a container with the same configuration (optionally pulling
/// the image first), starts it and removes the old one; on failure the old container is
/// put back.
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

    let call = |method: &str, path: String, body: Option<Value>| {
        let (client, addr) = (&client, &addr);
        let method = method.to_owned();
        async move {
            let mut req = axum::http::Request::builder().method(method.as_str()).uri(path);
            let body = match body {
                Some(b) => {
                    req = req.header("content-type", "application/json");
                    Body::from(serde_json::to_vec(&b).unwrap_or_default())
                }
                None => Body::empty(),
            };
            let req = req.body(body).map_err(ApiError::internal)?;
            let res = crane_docker::proxy::forward(client, addr, req).await.map_err(|e| {
                ApiError::new(axum::http::StatusCode::BAD_GATEWAY, "Docker request failed", format!("{e:?}"))
            })?;
            let status = res.status();
            let bytes =
                http_body_util::BodyExt::collect(res.into_body()).await.map(|c| c.to_bytes()).unwrap_or_default();
            if !status.is_success() && status != axum::http::StatusCode::NOT_MODIFIED {
                let msg = serde_json::from_slice::<Value>(&bytes)
                    .ok()
                    .and_then(|v| v["message"].as_str().map(str::to_owned))
                    .unwrap_or_else(|| String::from_utf8_lossy(&bytes).into_owned());
                return Err(ApiError::new(axum::http::StatusCode::BAD_GATEWAY, "Docker request failed", msg));
            }
            Ok(serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null))
        }
    };
    let enc = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();

    if pull {
        let auth_header = super::registries::pull_auth(&state, &image, None).await?;
        let mut req = axum::http::Request::post(format!("/images/create?fromImage={}", enc(&image)));
        if let Some(h) = auth_header {
            req = req.header("x-registry-auth", h);
        }
        let res = crane_docker::proxy::forward(&client, &addr, req.body(Body::empty()).map_err(ApiError::internal)?)
            .await
            .map_err(|e| ApiError::new(axum::http::StatusCode::BAD_GATEWAY, "Pull failed", format!("{e:?}")))?;
        let ok = res.status().is_success();
        let _ = http_body_util::BodyExt::collect(res.into_body()).await;
        if !ok {
            return Err(ApiError::new(axum::http::StatusCode::BAD_GATEWAY, "Pull failed", image));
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
