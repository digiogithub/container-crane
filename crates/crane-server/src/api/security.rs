//! Per-environment security settings for regular users (`SecuritySettings`, compatible
//! `PUT /api/endpoints/{id}/settings`) and their enforcement.
//!
//! "Regular users" are callers who are neither administrators nor environment
//! administrators (no `EnvironmentManage`). For them, container creation through the
//! Docker proxy, privileged exec, Swarm service specs and compose files of stacks are
//! checked against the settings. Defaults allow everything, as the reference does.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use crane_compat::endpoints::{Endpoint, EndpointSettingsUpdate, SecuritySettings};
use crane_core::rbac::{Access, Permission};
use serde_json::Value;

use super::auth::Auth;
use super::error::{ApiError, ApiResult, parse_body};
use crate::state::AppState;

const KEY: &str = "security_settings";

pub fn regular(acc: &Access) -> bool {
    !acc.admin && !acc.allows(Permission::EnvironmentManage)
}

/// Stored settings of an environment (defaults when never set).
pub async fn settings(state: &AppState, env: i64) -> ApiResult<(SecuritySettings, bool, Vec<Value>)> {
    let c = state.store().environment_config(env).await?;
    let s = c.get(KEY).and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
    let gpu = c.get("enable_gpu_management").and_then(Value::as_bool).unwrap_or(false);
    let gpus = c.get("gpus").and_then(Value::as_array).cloned().unwrap_or_default();
    Ok((s, gpu, gpus))
}

/// Fills the settings into a compatible environment.
pub async fn with_settings(state: &AppState, mut e: Endpoint) -> ApiResult<Endpoint> {
    (e.security_settings, e.enable_gpu_management, e.gpus) = settings(state, e.id).await?;
    Ok(e)
}

/// `PUT /api/endpoints/{id}/settings` (administrators).
pub async fn update(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<Json<Endpoint>> {
    auth.require_admin()?;
    let env = state.store().environment(id).await?;
    let p: EndpointSettingsUpdate = parse_body(&body)?;
    let mut config = state.store().environment_config(id).await?;
    let (mut s, _, _) = settings(&state, id).await?;
    p.apply(&mut s);
    let obj = config.as_object_mut().ok_or_else(|| ApiError::internal("environment configuration is not an object"))?;
    obj.insert(KEY.into(), serde_json::to_value(&s).map_err(ApiError::internal)?);
    if let Some(g) = p.enablegpumanagement {
        obj.insert("enable_gpu_management".into(), g.into());
    }
    if let Some(gpus) = p.gpus {
        obj.insert("gpus".into(), Value::Array(gpus));
    }
    state.store().set_environment_config(id, &config).await?;
    let e = super::environments::endpoint_dto(&state, env).await?;
    Ok(Json(e))
}

fn deny(what: &str) -> ApiError {
    ApiError::forbidden(format!("{what} is not allowed for regular users in this environment"))
}

fn non_empty(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
        _ => false,
    }
}

fn is_host(v: Option<&Value>) -> bool {
    v.and_then(Value::as_str).is_some_and(|m| m == "host")
}

/// `Binds` entries whose source is a host path (named volumes are fine).
fn bind_source(b: &str) -> bool {
    let src = b.split(':').next().unwrap_or_default();
    src.starts_with('/') || src.starts_with('.') || src.starts_with('~')
}

/// Checks a `POST /containers/create` body.
pub fn check_container(s: &SecuritySettings, body: &Value) -> ApiResult<()> {
    let hc = body.get("HostConfig").cloned().unwrap_or(Value::Null);
    let binds =
        hc.get("Binds").and_then(Value::as_array).is_some_and(|b| b.iter().filter_map(Value::as_str).any(bind_source));
    let bind_mounts = hc
        .get("Mounts")
        .and_then(Value::as_array)
        .is_some_and(|m| m.iter().any(|m| m.get("Type").and_then(Value::as_str) == Some("bind")));
    if !s.allow_bind_mounts_for_regular_users && (binds || bind_mounts) {
        return Err(deny("Bind mounting a host path"));
    }
    if !s.allow_privileged_mode_for_regular_users && hc.get("Privileged").and_then(Value::as_bool).unwrap_or(false) {
        return Err(deny("Privileged mode"));
    }
    if !s.allow_host_namespace_for_regular_users
        && ["PidMode", "IpcMode", "NetworkMode", "UTSMode", "UsernsMode"].iter().any(|k| is_host(hc.get(*k)))
    {
        return Err(deny("Sharing a host namespace"));
    }
    if !s.allow_device_mapping_for_regular_users
        && (non_empty(hc.get("Devices")) || non_empty(hc.get("DeviceRequests")))
    {
        return Err(deny("Mapping host devices"));
    }
    if !s.allow_container_capabilities_for_regular_users && non_empty(hc.get("CapAdd")) {
        return Err(deny("Adding capabilities"));
    }
    if !s.allow_sysctl_setting_for_regular_users && non_empty(hc.get("Sysctls")) {
        return Err(deny("Setting sysctls"));
    }
    Ok(())
}

/// Checks a `POST /containers/{id}/exec` body.
pub fn check_exec(s: &SecuritySettings, body: &Value) -> ApiResult<()> {
    if !s.allow_privileged_mode_for_regular_users && body.get("Privileged").and_then(Value::as_bool).unwrap_or(false) {
        return Err(deny("Privileged exec"));
    }
    Ok(())
}

/// Checks a Swarm service spec (`POST /services/create`, `/services/{id}/update`).
pub fn check_service(s: &SecuritySettings, body: &Value) -> ApiResult<()> {
    let cs = body.pointer("/TaskTemplate/ContainerSpec").cloned().unwrap_or(Value::Null);
    let bind = cs
        .get("Mounts")
        .and_then(Value::as_array)
        .is_some_and(|m| m.iter().any(|m| m.get("Type").and_then(Value::as_str) == Some("bind")));
    if !s.allow_bind_mounts_for_regular_users && bind {
        return Err(deny("Bind mounting a host path"));
    }
    if !s.allow_container_capabilities_for_regular_users && non_empty(cs.get("CapabilityAdd")) {
        return Err(deny("Adding capabilities"));
    }
    if !s.allow_sysctl_setting_for_regular_users && non_empty(cs.get("Sysctls")) {
        return Err(deny("Setting sysctls"));
    }
    if !s.allow_device_mapping_for_regular_users
        && non_empty(body.pointer("/TaskTemplate/Resources/Reservations/GenericResources"))
    {
        return Err(deny("Reserving devices"));
    }
    Ok(())
}

/// Checks the services of a compose file.
pub fn check_compose(s: &SecuritySettings, yaml: &str) -> ApiResult<()> {
    let doc: Value =
        serde_yaml_ng::from_str(yaml).map_err(|e| ApiError::bad_request(format!("Invalid compose file: {e}")))?;
    let Some(services) = doc.get("services").and_then(Value::as_object) else { return Ok(()) };
    for svc in services.values() {
        let host_volume = svc.get("volumes").and_then(Value::as_array).is_some_and(|vs| {
            vs.iter().any(|v| match v {
                Value::String(s) => bind_source(s),
                Value::Object(o) => o.get("type").and_then(Value::as_str) == Some("bind"),
                _ => false,
            })
        });
        if !s.allow_bind_mounts_for_regular_users && host_volume {
            return Err(deny("Bind mounting a host path"));
        }
        if !s.allow_privileged_mode_for_regular_users && svc.get("privileged").and_then(Value::as_bool).unwrap_or(false)
        {
            return Err(deny("Privileged mode"));
        }
        if !s.allow_host_namespace_for_regular_users
            && ["pid", "ipc", "network_mode", "uts", "userns_mode"].iter().any(|k| is_host(svc.get(*k)))
        {
            return Err(deny("Sharing a host namespace"));
        }
        if !s.allow_device_mapping_for_regular_users && non_empty(svc.get("devices")) {
            return Err(deny("Mapping host devices"));
        }
        if !s.allow_container_capabilities_for_regular_users && non_empty(svc.get("cap_add")) {
            return Err(deny("Adding capabilities"));
        }
        if !s.allow_sysctl_setting_for_regular_users && non_empty(svc.get("sysctls")) {
            return Err(deny("Setting sysctls"));
        }
    }
    Ok(())
}

/// For stacks on Docker environments: stack management and the compose file.
pub async fn check_stack(state: &AppState, acc: &Access, env: i64, compose: Option<&str>) -> ApiResult<()> {
    if !regular(acc) {
        return Ok(());
    }
    let (s, _, _) = settings(state, env).await?;
    if !s.allow_stack_management_for_regular_users {
        return Err(deny("Managing stacks"));
    }
    if let Some(y) = compose {
        check_compose(&s, y)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn strict() -> SecuritySettings {
        SecuritySettings {
            allow_bind_mounts_for_regular_users: false,
            allow_privileged_mode_for_regular_users: false,
            allow_volume_browser_for_regular_users: false,
            allow_host_namespace_for_regular_users: false,
            allow_device_mapping_for_regular_users: false,
            allow_stack_management_for_regular_users: false,
            allow_container_capabilities_for_regular_users: false,
            allow_sysctl_setting_for_regular_users: false,
            enable_host_management_features: false,
        }
    }

    #[test]
    fn containers() {
        let s = strict();
        assert!(check_container(&s, &json!({"Image": "x", "HostConfig": {"Binds": ["data:/data"]}})).is_ok());
        for hc in [
            json!({"Binds": ["/etc:/x:ro"]}),
            json!({"Mounts": [{"Type": "bind", "Source": "/", "Target": "/h"}]}),
            json!({"Privileged": true}),
            json!({"PidMode": "host"}),
            json!({"NetworkMode": "host"}),
            json!({"Devices": [{"PathOnHost": "/dev/kvm"}]}),
            json!({"CapAdd": ["SYS_ADMIN"]}),
            json!({"Sysctls": {"net.ipv4.ip_forward": "1"}}),
        ] {
            assert!(check_container(&s, &json!({"HostConfig": hc})).is_err(), "{hc}");
            assert!(check_container(&SecuritySettings::default(), &json!({"HostConfig": hc})).is_ok());
        }
        assert!(check_exec(&s, &json!({"Privileged": true})).is_err());
        assert!(
            check_service(&s, &json!({"TaskTemplate": {"ContainerSpec": {"Mounts": [{"Type": "bind"}]}}})).is_err()
        );
    }

    #[test]
    fn compose() {
        let s = strict();
        assert!(check_compose(&s, "services:\n  a:\n    image: x\n    volumes: [data:/d]\n").is_ok());
        for svc in [
            "volumes: ['/var/run/docker.sock:/var/run/docker.sock']",
            "volumes: [{type: bind, source: /, target: /h}]",
            "privileged: true",
            "network_mode: host",
            "pid: host",
            "cap_add: [NET_ADMIN]",
            "devices: ['/dev/fuse:/dev/fuse']",
            "sysctls: {net.core.somaxconn: 1024}",
        ] {
            let y = format!("services:\n  a:\n    image: x\n    {svc}\n");
            assert!(check_compose(&s, &y).is_err(), "{svc}");
        }
    }
}
