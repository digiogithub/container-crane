//! Environments: native CRUD, compatible list/get, role bindings and teams admin, and
//! the Docker API proxy.

use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::{Path, Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use crane_compat::endpoints::{Endpoint, endpoint_status, endpoint_type};
use crane_compat::users::{User as UserDto, UserCreatePayload};
use crane_core::model::{Environment, EnvironmentKind, GlobalRole, UNASSIGNED_GROUP_ID};
use crane_core::rbac::{Access, Permission, RoleBinding, Target, effective_access};
use crane_docker::engine::EngineAddr;
use crane_store::{NewEnvironment, NewUser};
use serde::{Deserialize, Serialize};

use super::auth::Auth;
use super::error::{ApiError, ApiResult, parse_body};
use crate::state::AppState;

fn compat_type(k: EnvironmentKind) -> i64 {
    match k {
        EnvironmentKind::Docker => endpoint_type::DOCKER,
        EnvironmentKind::DockerAgent => endpoint_type::AGENT_ON_DOCKER,
        EnvironmentKind::DockerEdgeAgent => endpoint_type::EDGE_AGENT_ON_DOCKER,
        EnvironmentKind::KubernetesLocal | EnvironmentKind::KubernetesKubeconfig => endpoint_type::KUBERNETES_LOCAL,
        EnvironmentKind::KubernetesAgent => endpoint_type::AGENT_ON_KUBERNETES,
        EnvironmentKind::KubernetesEdgeAgent => endpoint_type::EDGE_AGENT_ON_KUBERNETES,
    }
}

fn to_compat(e: &Environment, snaps: &[crane_store::Snapshot]) -> Endpoint {
    let snap = snaps.iter().find(|s| s.environment_id == e.id);
    Endpoint {
        id: e.id,
        name: e.name.clone(),
        kind: compat_type(e.kind),
        url: e.url.clone(),
        public_url: e.public_url.clone().unwrap_or_default(),
        group_id: e.group_id,
        tag_ids: e.tag_ids.clone(),
        status: snap.map(|s| s.status).unwrap_or(endpoint_status::UP),
        snapshots: snap.filter(|s| s.status == endpoint_status::UP).map(|s| vec![s.data.clone()]).unwrap_or_default(),
        user_access_policies: Default::default(),
        team_access_policies: Default::default(),
        security_settings: Default::default(),
        enable_gpu_management: false,
        gpus: vec![],
        edge: Default::default(),
    }
}

type PolicyMap = serde_json::Map<String, serde_json::Value>;

/// `UserAccessPolicies` / `TeamAccessPolicies` of a scope, from our role bindings
/// (`{"<id>": {"RoleId": n}}`). Shown to administrators only, as upstream.
pub(crate) async fn access_policies(
    state: &AppState,
    auth: &Auth,
) -> ApiResult<impl Fn(crane_core::rbac::Scope) -> (PolicyMap, PolicyMap) + use<>> {
    let bindings: Vec<crane_core::rbac::RoleBinding> = if auth.principal.is_admin() {
        state.store().role_bindings().await?.into_iter().map(|(_, b)| b).collect()
    } else {
        vec![]
    };
    Ok(move |scope| {
        let (mut users, mut teams) = (PolicyMap::new(), PolicyMap::new());
        for b in bindings.iter().filter(|b| b.scope == scope) {
            let v = serde_json::json!({"RoleId": b.role.id()});
            match b.subject {
                crane_core::rbac::Subject::User(id) => users.insert(id.to_string(), v),
                crane_core::rbac::Subject::Team(id) => teams.insert(id.to_string(), v),
            };
        }
        (users, teams)
    })
}

fn with_policies(mut e: Endpoint, policies: &impl Fn(crane_core::rbac::Scope) -> (PolicyMap, PolicyMap)) -> Endpoint {
    (e.user_access_policies, e.team_access_policies) = policies(crane_core::rbac::Scope::Environment(e.id));
    e
}

pub(crate) async fn access(state: &AppState, auth: &Auth, env: &Environment) -> ApiResult<Access> {
    let bindings = state.store().role_bindings_for(auth.user.id, &auth.principal.teams).await?;
    Ok(effective_access(&auth.principal, Target { environment: env.id, group: env.group_id }, &bindings))
}

pub(crate) async fn visible(state: &AppState, auth: &Auth) -> ApiResult<Vec<Environment>> {
    let all = state.store().environments().await?;
    if auth.principal.is_admin() {
        return Ok(all);
    }
    let bindings = state.store().role_bindings_for(auth.user.id, &auth.principal.teams).await?;
    Ok(all
        .into_iter()
        .filter(|e| {
            effective_access(&auth.principal, Target { environment: e.id, group: e.group_id }, &bindings).has_any()
        })
        .collect())
}

/// Filters of `GET /api/endpoints`: `start`, `limit` (0 = all), `search` (name or
/// URL, case-insensitive), and id lists `types`, `groupIds`, `tagIds`, `endpointIds`,
/// `excludeIds` (repeated, `[]`-suffixed or comma-separated). `tagsPartialMatch=true`
/// keeps environments with any of `tagIds` instead of all.
#[derive(Debug, Default, PartialEq)]
struct EndpointFilter {
    start: usize,
    limit: usize,
    search: Option<String>,
    types: Vec<i64>,
    group_ids: Vec<i64>,
    tag_ids: Vec<i64>,
    tags_partial: bool,
    ids: Vec<i64>,
    exclude: Vec<i64>,
    /// `edgeAsync`: keep only async (true) or only standard (false) edge environments.
    edge_async: Option<bool>,
}

impl EndpointFilter {
    fn parse(query: Option<&str>) -> Self {
        let mut f = Self::default();
        for (k, v) in url::form_urlencoded::parse(query.unwrap_or("").as_bytes()) {
            let ids = || v.split(',').filter_map(|x| x.trim().parse::<i64>().ok()).collect::<Vec<_>>();
            match k.trim_end_matches("[]") {
                "start" => f.start = v.parse().unwrap_or(0),
                "limit" => f.limit = v.parse().unwrap_or(0),
                "search" if !v.trim().is_empty() => f.search = Some(v.trim().to_lowercase()),
                "types" => f.types.extend(ids()),
                "groupIds" => f.group_ids.extend(ids()),
                "tagIds" => f.tag_ids.extend(ids()),
                "tagsPartialMatch" => f.tags_partial = v == "true",
                "endpointIds" => f.ids.extend(ids()),
                "excludeIds" => f.exclude.extend(ids()),
                "edgeAsync" => f.edge_async = v.parse().ok(),
                _ => {}
            }
        }
        f
    }

    fn keeps(&self, e: &Endpoint) -> bool {
        let tags = if self.tags_partial {
            self.tag_ids.iter().any(|t| e.tag_ids.contains(t))
        } else {
            self.tag_ids.iter().all(|t| e.tag_ids.contains(t))
        };
        (self.types.is_empty() || self.types.contains(&e.kind))
            && (self.group_ids.is_empty() || self.group_ids.contains(&e.group_id))
            && (self.tag_ids.is_empty() || tags)
            && (self.ids.is_empty() || self.ids.contains(&e.id))
            && !self.exclude.contains(&e.id)
            && self.edge_async.is_none_or(|a| !e.edge.is_edge || e.edge.edge.async_mode == a)
            && self
                .search
                .as_ref()
                .is_none_or(|s| e.name.to_lowercase().contains(s) || e.url.to_lowercase().contains(s))
    }
}

/// `GET /api/endpoints` (compatible), with the filters above; `X-Total-Count` is the
/// number of matches before paging, `X-Total-Available` the number visible at all.
pub async fn compat_list(
    State(state): State<AppState>,
    auth: Auth,
    axum::extract::RawQuery(query): axum::extract::RawQuery,
) -> ApiResult<Response> {
    let f = EndpointFilter::parse(query.as_deref());
    let snaps = state.store().snapshots().await?;
    let policies = access_policies(&state, &auth).await?;
    let admin = auth.principal.is_admin();
    let mut all: Vec<Endpoint> = Vec::new();
    for e in visible(&state, &auth).await? {
        let dto = with_edge(&state, &e, with_policies(to_compat(&e, &snaps), &policies), admin).await?;
        all.push(super::security::with_settings(&state, dto).await?);
    }
    let available = all.len();
    let matched: Vec<Endpoint> = all.into_iter().filter(|e| f.keeps(e)).collect();
    let total = matched.len();
    let page: Vec<Endpoint> =
        matched.into_iter().skip(f.start).take(if f.limit == 0 { usize::MAX } else { f.limit }).collect();
    let mut res = Json(page).into_response();
    res.headers_mut().insert("x-total-count", total.into());
    res.headers_mut().insert("x-total-available", available.into());
    Ok(res)
}

/// `GET /api/endpoints/summary`: counts of the environments the caller sees, by status
/// and by type (`Docker`, `Kubernetes`, `Agent`, `EdgeAgent`) and group.
pub async fn summary(State(state): State<AppState>, auth: Auth) -> ApiResult<Json<serde_json::Value>> {
    let snaps = state.store().snapshots().await?;
    let envs = visible(&state, &auth).await?;
    let mut by_type: std::collections::BTreeMap<&str, usize> = Default::default();
    let mut by_group: std::collections::BTreeMap<String, usize> = Default::default();
    let mut up = 0;
    for e in &envs {
        if with_edge(&state, e, to_compat(e, &snaps), false).await?.status == endpoint_status::UP {
            up += 1;
        }
        let t = match e.kind {
            EnvironmentKind::Docker => "Docker",
            EnvironmentKind::KubernetesLocal | EnvironmentKind::KubernetesKubeconfig => "Kubernetes",
            EnvironmentKind::DockerAgent | EnvironmentKind::KubernetesAgent => "Agent",
            EnvironmentKind::DockerEdgeAgent | EnvironmentKind::KubernetesEdgeAgent => "EdgeAgent",
        };
        *by_type.entry(t).or_default() += 1;
        *by_group.entry(e.group_id.to_string()).or_default() += 1;
    }
    let docker = envs.iter().filter(|e| e.kind.is_docker()).count();
    Ok(Json(serde_json::json!({
        "Total": envs.len(),
        "Up": up,
        "Down": envs.len() - up,
        "Docker": docker,
        "Kubernetes": envs.len() - docker,
        "Types": by_type,
        "Groups": by_group,
    })))
}

/// `GET /api/users/{id}/effective-access` (administrators, or the user): for every
/// environment the user reaches, the role bindings that grant it and where they come
/// from (the user or a team; the environment or its group).
pub async fn user_effective_access(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> ApiResult<Json<Vec<serde_json::Value>>> {
    if !auth.principal.is_admin() && auth.user.id != id {
        return Err(ApiError::forbidden("Only administrators can see another user's access"));
    }
    let target = state.store().user(id).await?;
    let who = Auth::on_behalf_of(&state, &target.user.username).await?;
    let admin = who.principal.is_admin();
    let bindings = state.store().role_bindings_for(id, &who.principal.teams).await?;
    let teams: std::collections::HashMap<i64, String> =
        state.store().teams().await?.into_iter().map(|t| (t.id, t.name)).collect();
    let mut out = Vec::new();
    for e in state.store().environments().await? {
        let t = Target { environment: e.id, group: e.group_id };
        let applying = crane_core::rbac::applying_bindings(&who.principal, t, &bindings);
        if !admin && applying.is_empty() {
            continue;
        }
        let acc = effective_access(&who.principal, t, &bindings);
        let roles: Vec<serde_json::Value> = applying
            .iter()
            .map(|b| {
                let (source, team) = match b.subject {
                    crane_core::rbac::Subject::User(_) => ("user", None),
                    crane_core::rbac::Subject::Team(tid) => ("team", Some(tid)),
                };
                let scope = match b.scope {
                    crane_core::rbac::Scope::Environment(_) => "environment",
                    crane_core::rbac::Scope::EnvironmentGroup(_) => "group",
                };
                serde_json::json!({
                    "RoleId": b.role.id(),
                    "RoleName": b.role.name(),
                    "Source": source,
                    "TeamId": team,
                    "TeamName": team.and_then(|t| teams.get(&t).cloned()),
                    "Scope": scope,
                })
            })
            .collect();
        let mut perms: Vec<String> = acc.permissions.iter().map(|p| format!("{p:?}")).collect();
        perms.sort();
        out.push(serde_json::json!({
            "EnvironmentId": e.id,
            "EnvironmentName": e.name,
            "GroupId": e.group_id,
            "Admin": admin,
            "Roles": roles,
            "Permissions": perms,
            "OwnershipRestricted": acc.ownership_restricted,
            "NamespaceRestricted": acc.namespace_restricted,
        }));
    }
    Ok(Json(out))
}

/// Adds the edge fields (and heartbeat-based status) of edge environments; the edge
/// ID only for administrators (`show_id`).
async fn with_edge(state: &AppState, env: &Environment, mut e: Endpoint, show_id: bool) -> ApiResult<Endpoint> {
    if env.kind.is_edge() {
        let config = state.store().environment_config(env.id).await?;
        e.edge = super::edge::compat_fields(state, env, &config, show_id);
        e.status = if e.edge.heartbeat { endpoint_status::UP } else { endpoint_status::DOWN };
    }
    Ok(e)
}

/// Compatible view of one environment with its latest snapshot.
pub async fn endpoint_dto(state: &AppState, env: Environment) -> ApiResult<Endpoint> {
    let e = with_edge(state, &env, to_compat(&env, &state.store().snapshots().await?), false).await?;
    super::security::with_settings(state, e).await
}

/// `GET /api/endpoints/{id}` (compatible).
pub async fn compat_get(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<Json<Endpoint>> {
    let env = state.store().environment(id).await?;
    if !access(&state, &auth, &env).await?.has_any() {
        return Err(ApiError::forbidden("No access to this environment"));
    }
    let policies = access_policies(&state, &auth).await?;
    let e = with_policies(to_compat(&env, &state.store().snapshots().await?), &policies);
    let e = with_edge(&state, &env, e, auth.principal.is_admin()).await?;
    Ok(Json(super::security::with_settings(&state, e).await?))
}

/// Native environment payload.
#[derive(Debug, Serialize, Deserialize)]
pub struct EnvironmentDto {
    #[serde(default)]
    pub id: i64,
    pub name: String,
    pub kind: EnvironmentKind,
    pub url: String,
    #[serde(default)]
    pub public_url: Option<String>,
    #[serde(default)]
    pub group_id: Option<i64>,
    #[serde(default)]
    pub tag_ids: Vec<i64>,
    /// Kubeconfig YAML for `kubernetes_kubeconfig` environments (write-only).
    #[serde(default, skip_serializing)]
    pub kubeconfig: Option<String>,
    /// TLS material for `tcp://` Docker engines (write-only).
    #[serde(default, skip_serializing)]
    pub tls: Option<crane_docker::engine::TlsMaterial>,
    /// Whether the environment uses TLS (read-only).
    #[serde(default, skip_deserializing)]
    pub tls_enabled: bool,
    /// Edge environments: `host:port` of the tunnel written into the edge key
    /// (write-only; default: the URL's host with the tunnel listener's port).
    #[serde(default, skip_serializing)]
    pub tunnel_addr: Option<String>,
    /// Edge environments: seconds between polls (write-only; default
    /// `--edge-checkin-interval`).
    #[serde(default, skip_serializing)]
    pub checkin_interval: Option<u64>,
    /// Edge environments: the agent's edge ID, a UUID (write-only; default: a random
    /// one, returned in `edge`).
    #[serde(default, skip_serializing)]
    pub edge_id: Option<String>,
    /// Edge environments: key, association and tunnel state (read-only).
    #[serde(default, skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub edge: Option<super::edge::EdgeView>,
}

impl From<Environment> for EnvironmentDto {
    fn from(e: Environment) -> Self {
        Self {
            id: e.id,
            name: e.name,
            kind: e.kind,
            url: e.url,
            public_url: e.public_url,
            group_id: Some(e.group_id),
            tag_ids: e.tag_ids,
            kubeconfig: None,
            tls: None,
            tls_enabled: false,
            tunnel_addr: None,
            checkin_interval: None,
            edge_id: None,
            edge: None,
        }
    }
}

/// `GET /api/crane/environments`.
pub async fn list(State(state): State<AppState>, auth: Auth) -> ApiResult<Json<Vec<EnvironmentDto>>> {
    let mut out = Vec::new();
    for e in visible(&state, &auth).await? {
        let config = state.store().environment_config(e.id).await?;
        let tls = config.get("tls_secret").is_some() || config.get("agent_cert_sha256").is_some();
        let edge = super::edge::view(&state, &e, &config, auth.principal.is_admin());
        out.push(EnvironmentDto { tls_enabled: tls, edge, ..e.into() });
    }
    Ok(Json(out))
}

/// `POST /api/crane/environments` (admin).
pub async fn create(
    State(state): State<AppState>,
    auth: Auth,
    Json(p): Json<EnvironmentDto>,
) -> ApiResult<impl IntoResponse> {
    auth.require_admin()?;
    let created = create_environment(&state, p).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

/// Validates, stores secrets and creates an environment (shared by the native and the
/// compatible API).
pub(crate) async fn create_environment(state: &AppState, p: EnvironmentDto) -> ApiResult<EnvironmentDto> {
    if p.name.trim().is_empty() {
        return Err(ApiError::bad_request("Name is required"));
    }
    let mut url = p.url.clone();
    let mut kind = p.kind;
    let mut config = serde_json::Map::new();
    match p.kind {
        EnvironmentKind::Docker => {
            let addr = EngineAddr::parse(&p.url).map_err(|e| ApiError::bad_request(e.to_string()))?;
            if let Some(m) = &p.tls {
                let EngineAddr::Tcp { host, .. } = &addr else {
                    return Err(ApiError::bad_request("TLS applies to tcp:// engines only"));
                };
                crane_docker::engine::EngineTls::new(m, host).map_err(|e| ApiError::bad_request(e.to_string()))?;
                let plain = serde_json::to_vec(m).map_err(ApiError::internal)?;
                let ct = state.secrets().encrypt(&plain).map_err(ApiError::internal)?;
                config.insert("tls_secret".into(), state.store().put_secret("docker_tls", &ct).await?.into());
            }
        }
        EnvironmentKind::DockerAgent | EnvironmentKind::KubernetesAgent => {
            // Agents always speak TLS; accept https:// (or no scheme) as an alias of tcp://.
            let addr = EngineAddr::parse(&crate::state::agent_url(&p.url))
                .map_err(|e| ApiError::bad_request(e.to_string()))?;
            let EngineAddr::Tcp { host, port } = &addr else {
                return Err(ApiError::bad_request("Agent URL must be tcp://host:9001"));
            };
            // Trust on first use: pin the agent's self-signed certificate now.
            let pin = crane_docker::agent::fetch_certificate_sha256(host, *port)
                .await
                .map_err(|e| ApiError::bad_request(e.to_string()))?;
            // The agent says which platform it runs on; that decides the kind (an
            // agent without the header keeps the requested kind).
            let info = crane_docker::agent::ping(host, *port, &pin)
                .await
                .map_err(|e| ApiError::bad_request(format!("The agent did not answer its ping: {e}")))?;
            kind = agent_kind(info.platform, kind);
            url = format!("tcp://{host}:{port}");
            config.insert("agent_cert_sha256".into(), pin.into());
            if let Some(v) = info.version {
                config.insert("agent_version".into(), v.into());
            }
        }
        EnvironmentKind::DockerEdgeAgent | EnvironmentKind::KubernetesEdgeAgent => {
            let (server, edge) = super::edge::edge_config(
                state,
                &p.url,
                p.tunnel_addr.as_deref(),
                p.checkin_interval,
                p.edge_id.as_deref(),
            )?;
            url = server;
            config.extend(edge);
        }
        EnvironmentKind::KubernetesLocal => url = "https://kubernetes.default.svc".into(),
        EnvironmentKind::KubernetesKubeconfig => {
            let kc = p.kubeconfig.as_deref().ok_or_else(|| ApiError::bad_request("kubeconfig is required"))?;
            url = crane_kube::cluster::validate_kubeconfig(kc).map_err(|e| ApiError::bad_request(e.to_string()))?;
            let ct = state.secrets().encrypt(kc.as_bytes()).map_err(ApiError::internal)?;
            config.insert("kubeconfig_secret".into(), state.store().put_secret("kubeconfig", &ct).await?.into());
        }
    }
    let env = state
        .store()
        .create_environment(NewEnvironment {
            id: None,
            name: p.name.trim().into(),
            kind,
            url,
            public_url: p.public_url,
            group_id: p.group_id.unwrap_or(UNASSIGNED_GROUP_ID),
            tag_ids: p.tag_ids,
        })
        .await?;
    let tls_enabled = config.contains_key("tls_secret") || config.contains_key("agent_cert_sha256");
    let config = serde_json::Value::Object(config);
    if config.as_object().is_some_and(|c| !c.is_empty()) {
        state.store().set_environment_config(env.id, &config).await?;
    }
    // Only administrators create environments.
    let edge = super::edge::view(state, &env, &config, true);
    Ok(EnvironmentDto { tls_enabled, edge, ..EnvironmentDto::from(env) })
}

/// Environment kind of an agent from the platform it reports.
fn agent_kind(platform: Option<crane_docker::agent::AgentPlatform>, requested: EnvironmentKind) -> EnvironmentKind {
    match platform {
        Some(crane_docker::agent::AgentPlatform::Docker) => EnvironmentKind::DockerAgent,
        Some(crane_docker::agent::AgentPlatform::Kubernetes) => EnvironmentKind::KubernetesAgent,
        None => requested,
    }
}

/// `POST /api/endpoints` (admin): compatible creation from multipart/form-data
/// (`EndpointCreationType` 1 Docker API, 2 agent on Docker or Kubernetes, 4 edge agent
/// (`URL` is the address the agent polls; optional `EdgeTunnelServerAddress`,
/// `EdgeCheckinInterval`), 5 local Kubernetes).
pub async fn compat_create(
    State(state): State<AppState>,
    auth: Auth,
    mut form: axum::extract::Multipart,
) -> ApiResult<Json<Endpoint>> {
    auth.require_admin()?;
    let mut fields: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    while let Some(field) = form.next_field().await.map_err(|e| ApiError::bad_request(e.body_text()))? {
        let name = field.name().unwrap_or_default().to_ascii_lowercase();
        let value = field.text().await.map_err(|e| ApiError::bad_request(e.body_text()))?;
        if value.len() > 1024 * 1024 {
            return Err(ApiError::bad_request(format!("Field {name} is too large")));
        }
        fields.insert(name, value);
    }
    let get = |k: &str| fields.get(k).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
    let flag = |k: &str| get(k).is_some_and(|v| v.eq_ignore_ascii_case("true") || v == "1");
    let creation: i64 = get("endpointcreationtype")
        .ok_or_else(|| ApiError::bad_request("EndpointCreationType is required"))?
        .parse()
        .map_err(|_| ApiError::bad_request("Invalid EndpointCreationType"))?;
    let raw_url = get("url").unwrap_or_default();
    let with_scheme = |u: &str| if u.contains("://") { u.to_owned() } else { format!("tcp://{u}") };
    let (kind, url) = match creation {
        1 if raw_url.is_empty() => (EnvironmentKind::Docker, "unix:///var/run/docker.sock".to_owned()),
        1 => (EnvironmentKind::Docker, with_scheme(&raw_url)),
        // Docker or Kubernetes: decided by the agent's ping.
        2 if !raw_url.is_empty() => (EnvironmentKind::DockerAgent, with_scheme(&raw_url)),
        // Docker or Kubernetes: decided by the agent's first poll.
        4 => (EnvironmentKind::DockerEdgeAgent, raw_url.clone()),
        5 => (EnvironmentKind::KubernetesLocal, String::new()),
        2 => return Err(ApiError::bad_request("URL is required for agent environments")),
        _ => return Err(ApiError::bad_request("This environment creation type is not supported yet")),
    };
    // TLS only means something for tcp:// engines; clients (the Terraform provider) send
    // `TLS=true` for sockets too, which the reference ignores.
    let tls = (kind == EnvironmentKind::Docker && flag("tls") && url.starts_with("tcp://")).then(|| {
        crane_docker::engine::TlsMaterial {
            ca_pem: get("tlscacertfile"),
            cert_pem: get("tlscertfile"),
            key_pem: get("tlskeyfile"),
            skip_verify: flag("tlsskipverify"),
        }
    });
    let tag_ids: Vec<i64> = match get("tagids") {
        Some(t) => serde_json::from_str(&t).map_err(|_| ApiError::bad_request("TagIds must be a JSON array"))?,
        None => vec![],
    };
    let group_id = match get("groupid") {
        Some(g) => Some(g.parse().map_err(|_| ApiError::bad_request("Invalid GroupID"))?),
        None => None,
    };
    if let Some(g) = group_id {
        state.store().group(g).await?;
    }
    let created = create_environment(
        &state,
        EnvironmentDto {
            id: 0,
            name: get("name").unwrap_or_default(),
            kind,
            url,
            public_url: get("publicurl"),
            group_id,
            tag_ids,
            kubeconfig: None,
            tls,
            tls_enabled: false,
            tunnel_addr: get("edgetunnelserveraddress"),
            checkin_interval: get("edgecheckininterval").and_then(|v| v.parse().ok()),
            edge_id: get("edgeid"),
            edge: None,
        },
    )
    .await?;
    let env = state.store().environment(created.id).await?;
    Ok(Json(with_edge(&state, &env, to_compat(&env, &[]), true).await?))
}

/// `DELETE /api/crane/environments/{id}` (admin).
pub async fn delete(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    auth.require_admin()?;
    let config = state.store().environment_config(id).await?;
    for key in ["kubeconfig_secret", "tls_secret"] {
        if let Some(sid) = config[key].as_i64() {
            state.store().delete_secret(sid).await?;
        }
    }
    state.store().delete_environment(id).await?;
    state.forget_engine(id);
    state.tunnels().forget(id);
    let _ = std::fs::remove_dir_all(super::groups::tls_upload_dir(&state, id));
    Ok(StatusCode::NO_CONTENT)
}

/// Role binding in the native API.
#[derive(Debug, Serialize, Deserialize)]
pub struct RoleBindingDto {
    #[serde(default)]
    pub id: i64,
    #[serde(flatten)]
    pub binding: RoleBinding,
}

/// `GET /api/crane/role-bindings` (admin).
pub async fn list_bindings(State(state): State<AppState>, auth: Auth) -> ApiResult<Json<Vec<RoleBindingDto>>> {
    auth.require_admin()?;
    Ok(Json(
        state.store().role_bindings().await?.into_iter().map(|(id, binding)| RoleBindingDto { id, binding }).collect(),
    ))
}

/// `POST /api/crane/role-bindings` (admin): create or replace.
pub async fn put_binding(
    State(state): State<AppState>,
    auth: Auth,
    Json(b): Json<RoleBinding>,
) -> ApiResult<impl IntoResponse> {
    auth.require_admin()?;
    let id = state.store().put_role_binding(b).await?;
    Ok((StatusCode::CREATED, Json(RoleBindingDto { id, binding: b })))
}

/// `DELETE /api/crane/role-bindings/{id}` (admin).
pub async fn delete_binding(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    auth.require_admin()?;
    state.store().delete_role_binding(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
pub struct TeamDto {
    pub name: String,
    #[serde(default)]
    pub members: Vec<i64>,
}

/// `POST /api/crane/teams` (admin).
pub async fn create_team(
    State(state): State<AppState>,
    auth: Auth,
    Json(t): Json<TeamDto>,
) -> ApiResult<impl IntoResponse> {
    auth.require_admin()?;
    let id = state.store().create_team(t.name.trim()).await?;
    for m in t.members {
        state.store().add_team_member(id, m, false).await?;
    }
    Ok((StatusCode::CREATED, Json(serde_json::json!({ "id": id }))))
}

/// `POST /api/users` (compatible, admin): create a user.
pub async fn create_user(State(state): State<AppState>, auth: Auth, body: Bytes) -> ApiResult<Json<UserDto>> {
    auth.require_admin()?;
    let p: UserCreatePayload = parse_body(&body)?;
    let role =
        GlobalRole::from_compat_code(p.role.unwrap_or(2)).ok_or_else(|| ApiError::bad_request("Invalid role"))?;
    let hash = if p.password.is_empty() {
        None // SSO-only user
    } else {
        crane_auth::password::check_policy(&p.password, state.config().password_min_length)
            .map_err(|e| ApiError::bad_request(e.to_string()))?;
        Some(crane_auth::password::hash(&p.password).map_err(ApiError::internal)?)
    };
    let u = state
        .store()
        .create_user(NewUser { id: None, username: p.username.trim().into(), password_hash: hash, role })
        .await?;
    Ok(Json(UserDto { id: u.id, username: u.username, role: u.role.compat_code() }))
}

/// `/images/create`, optionally behind an API version prefix (`/v1.45/images/create`).
/// Engine path without its API version prefix (`/v1.45/build` → `/build`).
pub(super) fn unversioned(path: &str) -> String {
    match path.strip_prefix("/v").and_then(|r| r.split_once('/')) {
        Some((ver, r)) if !ver.is_empty() && ver.chars().all(|c| c.is_ascii_digit() || c == '.') => format!("/{r}"),
        _ => path.to_owned(),
    }
}

fn is_image_create(path: &str) -> bool {
    unversioned(path) == "/images/create"
}

fn is_service_write(path: &str) -> bool {
    let p = unversioned(path);
    let seg: Vec<&str> = p.trim_start_matches('/').split('/').collect();
    matches!(seg.as_slice(), ["services", "create"] | ["services", _, "update"])
}

#[cfg(test)]
#[test]
fn image_create_paths() {
    assert!(is_image_create("/images/create"));
    assert!(is_image_create("/v1.45/images/create"));
    assert!(!is_image_create("/volumes/create"));
    assert!(!is_image_create("/vx/images/create"));
    assert!(is_service_write("/v1.45/services/create") && is_service_write("/services/abc/update"));
    assert!(!is_service_write("/services/abc") && !is_service_write("/services/abc/logs"));
    assert!(!is_image_create("/images/create/x"));
}

/// Access to an agent's file API (`/browse/*`), as the reference rules it: a volume
/// (`volumeID`) is open to environment managers, and to other users when the
/// environment allows the volume browser and, under ownership rules, the volume is
/// theirs; the host filesystem only to environment managers with host management on.
async fn check_browse(
    state: &AppState,
    auth: &Auth,
    env: &crane_core::model::Environment,
    acc: &crane_core::rbac::Access,
    client: &crane_docker::engine::EngineClient<Body>,
    addr: &crane_docker::engine::EngineAddr,
    volume: Option<&str>,
) -> ApiResult<()> {
    let (s, _, _) = super::security::settings(state, env.id).await?;
    let manager = acc.admin || acc.allows(Permission::EnvironmentManage);
    match volume.filter(|v| !v.is_empty()) {
        Some(_) if manager => Ok(()),
        Some(v) => {
            if !s.allow_volume_browser_for_regular_users {
                return Err(ApiError::forbidden("The volume browser is not enabled for regular users"));
            }
            if acc.ownership_restricted {
                let viewer = super::ownership::Viewer::load(state, auth, env).await?;
                super::ownership::check_item(&viewer, client, addr, crane_core::ownership::kind::VOLUME, v).await?;
            }
            Ok(())
        }
        None if manager && s.enable_host_management_features => Ok(()),
        None if manager => Err(ApiError::forbidden("Host management features are disabled for this environment")),
        None => Err(ApiError::forbidden("Browsing the host filesystem needs environment management rights")),
    }
}

/// `ANY /api/endpoints/{id}/docker/{*path}`: Docker Engine API proxy with RBAC.
/// Security settings for regular users on bodies that create containers, execs and
/// services (the body is buffered for those paths only).
async fn check_security(state: &AppState, env: i64, path: &str, body: Body) -> ApiResult<Body> {
    let seg: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let check: fn(&crane_compat::endpoints::SecuritySettings, &serde_json::Value) -> ApiResult<()> =
        match seg.as_slice() {
            ["containers", "create"] => super::security::check_container,
            ["containers", _, "exec"] => super::security::check_exec,
            ["services", "create"] | ["services", _, "update"] => super::security::check_service,
            _ => return Ok(body),
        };
    let bytes = axum::body::to_bytes(body, 16 << 20).await.map_err(|e| ApiError::bad_request(e.to_string()))?;
    let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
    let (s, _, _) = super::security::settings(state, env).await?;
    check(&s, &v)?;
    Ok(Body::from(bytes))
}

pub async fn docker_proxy(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, path)): Path<(i64, String)>,
    req: Request,
) -> ApiResult<Response> {
    let env = state.store().environment(id).await?;
    if !env.kind.is_docker() {
        return Err(ApiError::bad_request("Not a Docker environment"));
    }
    let engine_path = format!("/{path}");
    let permission = crane_docker::permissions::required(req.method(), &engine_path);
    let acc = access(&state, &auth, &env).await?;
    if !acc.has_any() {
        return Err(ApiError::forbidden("No access to this environment"));
    }
    if !acc.allows(permission) {
        return Err(ApiError::forbidden(format!("Missing permission {}", permission.as_str())));
    }
    if super::edge_async::is_async(&state, &env).await? {
        let path = unversioned(&engine_path);
        return super::edge_async::docker(&state, &auth, &env, &acc, req.method(), &path, req.uri().query()).await;
    }
    let (mut client, addr) = state.engine(&env).await.map_err(|e| ApiError::bad_request(e.to_string()))?;
    // Agents on a Swarm cluster run per-container calls on the node the client names;
    // name it when the client did not (before the ownership checks, which inspect too).
    if env.kind == EnvironmentKind::DockerAgent
        && !req.headers().contains_key(crane_docker::agent::HEADER_TARGET)
        && let Some(node) = super::agent_target::resolve(env.id, &client, &addr, &engine_path).await
        && let Ok(v) = axum::http::HeaderValue::from_str(&node)
    {
        client = client.with_header(axum::http::HeaderName::from_static("x-portaineragent-target"), v);
    }
    use super::ownership as own;
    // The agent's file API (`/browse/*`) reads and writes files on the host.
    if unversioned(&engine_path).trim_start_matches('/').split('/').next() == Some("browse") {
        let volume = req.uri().query().and_then(|q| {
            url::form_urlencoded::parse(q.as_bytes()).find(|(k, _)| k == "volumeID").map(|(_, v)| v.into_owned())
        });
        check_browse(&state, &auth, &env, &acc, &client, &addr, volume.as_deref()).await?;
    }
    // Resource ownership (ADR 0007) for ownership-restricted roles.
    let restricted = acc.ownership_restricted && !acc.admin;
    let target = if restricted { own::classify(req.method(), &engine_path) } else { own::Target::Other };
    let viewer = if restricted && target != own::Target::Other {
        Some(own::Viewer::load(&state, &auth, &env).await?)
    } else {
        None
    };
    let mut deleted: Option<(i64, String)> = None;
    if let Some(v) = &viewer {
        match &target {
            own::Target::Item { kind, id, delete } => {
                let canonical = own::check_item(v, &client, &addr, *kind, id).await?;
                if *delete {
                    deleted = canonical.map(|c| (*kind, c));
                }
            }
            own::Target::Exec(id) => own::check_exec(v, &client, &addr, id).await?,
            _ => {}
        }
    } else if req.method() == axum::http::Method::DELETE
        && let own::Target::Item { kind, id, delete: true } = own::classify(req.method(), &engine_path)
    {
        let obj = own::inspect(&client, &addr, &own::inspect_path(kind, &id)).await;
        deleted = obj.and_then(|o| own::object_id(kind, &o)).map(|c| (kind, c));
    }
    let (mut parts, mut body) = req.into_parts();
    // Hijacked calls (attach, exec start, BuildKit sessions): keep the client side of
    // the upgrade to join it with the engine's once both have switched protocols.
    let client_upgrade = crane_docker::proxy::upgrade_protocol(&parts.headers)
        .and_then(|_| parts.extensions.remove::<hyper::upgrade::OnUpgrade>());
    if super::security::regular(&acc) && parts.method == axum::http::Method::POST {
        body = check_security(&state, env.id, &unversioned(&engine_path), body).await?;
    }
    let pq = match parts.uri.query() {
        Some(q) => format!("{engine_path}?{q}"),
        None => engine_path,
    };
    parts.uri = pq.parse().map_err(|_| ApiError::bad_request("Invalid path"))?;
    if parts.method == axum::http::Method::POST && is_image_create(parts.uri.path()) {
        let image = parts
            .uri
            .query()
            .and_then(|q| {
                url::form_urlencoded::parse(q.as_bytes()).find(|(k, _)| k == "fromImage").map(|(_, v)| v.into_owned())
            })
            .unwrap_or_default();
        let given = parts.headers.get("x-registry-auth").and_then(|v| v.to_str().ok()).map(str::to_owned);
        let who = super::registries::RegistryUser::User(&auth);
        match super::registries::pull_auth(&state, &env, who, &image, given.as_deref()).await? {
            Some(h) => {
                let v = axum::http::HeaderValue::try_from(h)
                    .map_err(|_| ApiError::bad_request("Invalid X-Registry-Auth"))?;
                parts.headers.insert("x-registry-auth", v);
            }
            None => {
                parts.headers.remove("x-registry-auth");
            }
        }
    }
    // Service create/update pull on the nodes: send the registry credentials for the
    // service's image (taken from the spec) unless the caller gave their own.
    if parts.method == axum::http::Method::POST
        && is_service_write(parts.uri.path())
        && !parts.headers.contains_key("x-registry-auth")
    {
        let bytes = axum::body::to_bytes(body, 16 << 20).await.map_err(|e| ApiError::bad_request(e.to_string()))?;
        let spec: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
        let image = spec.pointer("/TaskTemplate/ContainerSpec/Image").and_then(serde_json::Value::as_str);
        if let Some(image) = image {
            let who = super::registries::RegistryUser::User(&auth);
            if let Some(h) = super::registries::pull_auth(&state, &env, who, image, None).await? {
                let v = axum::http::HeaderValue::try_from(h)
                    .map_err(|_| ApiError::bad_request("Invalid X-Registry-Auth"))?;
                parts.headers.insert("x-registry-auth", v);
            }
        }
        body = Body::from(bytes);
    }
    if parts.method == axum::http::Method::POST
        && unversioned(parts.uri.path()) == "/build"
        && !parts.headers.contains_key("x-registry-config")
        && acc.allows(Permission::RegistryUse)
    {
        let auths = super::registries::auths_for(&state, &env, super::registries::RegistryUser::User(&auth)).await?;
        if !auths.is_empty() {
            let v = axum::http::HeaderValue::try_from(crane_docker::registry::x_registry_config(&auths))
                .map_err(|_| ApiError::bad_request("Invalid registry configuration"))?;
            parts.headers.insert("x-registry-config", v);
        }
    }
    let mut res = crane_docker::proxy::forward(&client, &addr, axum::http::Request::from_parts(parts, body))
        .await
        .map_err(|e| match e {
            crane_docker::proxy::ProxyError::BadPath => ApiError::bad_request("Invalid path"),
            crane_docker::proxy::ProxyError::Unreachable(d) => {
                ApiError::new(StatusCode::BAD_GATEWAY, "Unable to reach the Docker environment", d)
            }
        })?;
    if res.status() == StatusCode::SWITCHING_PROTOCOLS {
        let Some(client_side) = client_upgrade else {
            return Err(ApiError::new(StatusCode::BAD_GATEWAY, "The engine switched protocols unasked", ""));
        };
        let engine_side = hyper::upgrade::on(&mut res);
        tokio::spawn(async move {
            match tokio::try_join!(client_side, engine_side) {
                Ok((c, e)) => {
                    let mut c = hyper_util::rt::TokioIo::new(c);
                    let mut e = hyper_util::rt::TokioIo::new(e);
                    let _ = tokio::io::copy_bidirectional(&mut c, &mut e).await;
                }
                Err(err) => tracing::debug!(error = %err, "hijacked engine call ended before the upgrade"),
            }
        });
        return Ok(res.map(Body::new));
    }
    let res = res.map(Body::new);
    if let Some((kind, id)) = deleted
        && res.status().is_success()
    {
        // Controls of removed resources go too (non-restricted deletes by name are
        // matched as given).
        let _ = state.store().delete_resource_control_for(kind, &id).await;
    }
    match (&viewer, &target) {
        (Some(v), own::Target::List(kind)) if res.status().is_success() => {
            let (mut parts, body) = own::buffer(res).await?;
            let filtered = own::filter_list(v, *kind, &body)
                .ok_or_else(|| ApiError::new(StatusCode::BAD_GATEWAY, "Unexpected engine response", ""))?;
            parts.headers.remove(axum::http::header::CONTENT_LENGTH);
            parts.headers.remove(axum::http::header::TRANSFER_ENCODING);
            Ok(Response::from_parts(parts, Body::from(filtered)))
        }
        (Some(_), own::Target::Create(kind)) if res.status().is_success() => {
            let (parts, body) = own::buffer(res).await?;
            if let Some(id) = own::created_id(*kind, &body) {
                own::own(&state, &auth, *kind, &id).await;
            }
            Ok(Response::from_parts(parts, Body::from(body)))
        }
        _ => Ok(res),
    }
}

/// `ANY /api/endpoints/{id}/kubernetes/{*path}`: Kubernetes API proxy with RBAC.
pub async fn kubernetes_proxy(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, path)): Path<(i64, String)>,
    req: Request,
) -> ApiResult<Response> {
    let env = state.store().environment(id).await?;
    if !env.kind.is_kubernetes() {
        return Err(ApiError::bad_request("Not a Kubernetes environment"));
    }
    let api_path = format!("/{path}");
    let permission = crane_kube::permissions::required(req.method(), &api_path);
    let acc = access(&state, &auth, &env).await?;
    if !acc.has_any() {
        return Err(ApiError::forbidden("No access to this environment"));
    }
    if !acc.allows(permission) {
        return Err(ApiError::forbidden(format!("Missing permission {}", permission.as_str())));
    }
    // Namespace access (ADR 0007): users whose roles are all namespace-scoped (standard,
    // read-only) are limited to granted namespaces plus `default`.
    let mut list_filter: Option<(std::collections::BTreeSet<String>, bool)> = None;
    if !acc.admin && acc.namespace_restricted {
        use crane_kube::scope::{Reach, classify};
        let mut allowed = state.store().namespaces_for(env.id, auth.user.id, &auth.principal.teams).await?;
        allowed.insert("default".to_owned());
        match classify(req.method(), &api_path, req.uri().query()) {
            None | Some(Reach::Cluster) => {
                return Err(ApiError::forbidden("Cluster-wide access is limited to environment administrators"));
            }
            Some(Reach::Namespace(ns)) if !allowed.contains(&ns) => {
                return Err(ApiError::forbidden(format!("No access to namespace {ns}")));
            }
            Some(Reach::Namespace(_) | Reach::Discovery | Reach::ClusterInfo) => {}
            Some(Reach::NamespaceList) => list_filter = Some((allowed, true)),
            Some(Reach::ClusterList) => list_filter = Some((allowed, false)),
        }
    }
    let client = state.kube_client(&env).await.map_err(|e| {
        ApiError::new(StatusCode::BAD_GATEWAY, "Unable to reach the Kubernetes environment", e.to_string())
    })?;
    let (mut parts, body) = req.into_parts();
    parts.uri = match parts.uri.query() {
        Some(q) => format!("{api_path}?{q}"),
        None => api_path,
    }
    .parse()
    .map_err(|_| ApiError::bad_request("Invalid path"))?;
    if list_filter.is_some() {
        // The response is rewritten: ask for plain, uncompressed JSON.
        parts.headers.insert(header::ACCEPT, header::HeaderValue::from_static("application/json"));
        parts.headers.remove(header::ACCEPT_ENCODING);
    }
    let bytes = axum::body::to_bytes(body, 16 * 1024 * 1024).await.map_err(|e| ApiError::bad_request(e.to_string()))?;
    let res = crane_kube::proxy::forward(&client, axum::http::Request::from_parts(parts, bytes)).await.map_err(
        |e| match e {
            crane_kube::proxy::ProxyError::BadPath => ApiError::bad_request("Invalid path"),
            crane_kube::proxy::ProxyError::Unreachable(d) => {
                ApiError::new(StatusCode::BAD_GATEWAY, "Unable to reach the Kubernetes environment", d)
            }
        },
    )?;
    if let Some((allowed, by_name)) = list_filter
        && res.status().is_success()
    {
        let (mut parts, body) = res.into_parts();
        let bytes = axum::body::to_bytes(Body::new(body), 64 * 1024 * 1024)
            .await
            .map_err(|e| ApiError::new(StatusCode::BAD_GATEWAY, "Kubernetes response too large", e.to_string()))?;
        let filtered = crane_kube::scope::filter_list(&bytes, &allowed, by_name)
            .ok_or_else(|| ApiError::new(StatusCode::BAD_GATEWAY, "Unexpected Kubernetes response", ""))?;
        // The body is rebuilt in full: drop the framing headers of the original
        // (API servers answer lists chunked; a stale `Transfer-Encoding` makes the
        // response invalid and the connection is closed without a reply).
        parts.headers.remove(header::CONTENT_LENGTH);
        parts.headers.remove(header::CONTENT_ENCODING);
        parts.headers.remove(header::TRANSFER_ENCODING);
        return Ok(Response::from_parts(parts, Body::from(filtered)));
    }
    Ok(res.map(Body::new))
}

/// `POST /api/endpoints/{id}/snapshot` (compatible, admin): snapshot now.
pub async fn compat_snapshot(State(state): State<AppState>, auth: Auth, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    auth.require_admin()?;
    let env = state.store().environment(id).await?;
    // Asked explicitly: edge environments open their tunnel for it.
    crate::jobs::snapshot_environment_with(&state, &env, true).await;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/endpoints/snapshot` (compatible, admin): snapshot every environment.
pub async fn compat_snapshot_all(State(state): State<AppState>, auth: Auth) -> ApiResult<StatusCode> {
    auth.require_admin()?;
    crate::jobs::snapshot_all(&state).await;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) fn valid_namespace(ns: &str) -> bool {
    !ns.is_empty()
        && ns.len() <= 63
        && ns.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !ns.starts_with('-')
        && !ns.ends_with('-')
}

async fn kube_env(state: &AppState, auth: &Auth, id: i64, ns: &str) -> ApiResult<Environment> {
    auth.require_admin()?;
    if !valid_namespace(ns) {
        return Err(ApiError::bad_request("Invalid namespace name"));
    }
    let env = state.store().environment(id).await?;
    if !env.kind.is_kubernetes() {
        return Err(ApiError::bad_request("Not a Kubernetes environment"));
    }
    Ok(env)
}

/// `GET /api/crane/environments/{id}/namespaces/{ns}/access` (admin).
pub async fn get_namespace_access(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns)): Path<(i64, String)>,
) -> ApiResult<Json<crane_store::NamespaceAccess>> {
    let env = kube_env(&state, &auth, id, &ns).await?;
    Ok(Json(state.store().namespace_access(env.id, &ns).await?))
}

/// `PUT /api/crane/environments/{id}/namespaces/{ns}/access` (admin): replaces the list.
pub async fn put_namespace_access(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, ns)): Path<(i64, String)>,
    Json(body): Json<crane_store::NamespaceAccess>,
) -> ApiResult<Json<crane_store::NamespaceAccess>> {
    let env = kube_env(&state, &auth, id, &ns).await?;
    state.store().set_namespace_access(env.id, &ns, &body).await?;
    Ok(Json(state.store().namespace_access(env.id, &ns).await?))
}

/// `POST /api/crane/environments/{id}/nodes/{node}/{action}` with action `cordon`,
/// `uncordon` or `drain` (needs `environment.manage`). Drain returns the eviction report.
pub async fn node_action(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, node, action)): Path<(i64, String, String)>,
) -> ApiResult<Json<crane_kube::nodes::DrainReport>> {
    let env = state.store().environment(id).await?;
    if !env.kind.is_kubernetes() {
        return Err(ApiError::bad_request("Not a Kubernetes environment"));
    }
    if !access(&state, &auth, &env).await?.allows(crane_core::rbac::Permission::EnvironmentManage) {
        return Err(ApiError::forbidden("Missing permission environment.manage"));
    }
    if !crane_kube::exec::valid_name(&node, 253) {
        return Err(ApiError::bad_request("Invalid node name"));
    }
    let client = state.kube_client(&env).await.map_err(|e| {
        ApiError::new(StatusCode::BAD_GATEWAY, "Unable to reach the Kubernetes environment", e.to_string())
    })?;
    let kube_err = |e: crane_kube::nodes::NodeError| {
        ApiError::new(StatusCode::BAD_GATEWAY, "Node operation failed", e.to_string())
    };
    let report = match action.as_str() {
        "cordon" | "uncordon" => {
            crane_kube::nodes::set_unschedulable(&client, &node, action == "cordon").await.map_err(kube_err)?;
            Default::default()
        }
        "drain" => crane_kube::nodes::drain(&client, &node).await.map_err(kube_err)?,
        _ => return Err(ApiError::bad_request("Unknown node action")),
    };
    Ok(Json(report))
}

#[cfg(test)]
mod filter_tests {
    use super::*;

    #[test]
    fn endpoint_filters() {
        let f = EndpointFilter::parse(Some("start=1&limit=2&search=Prod&types[]=1&types=2,5&tagIds=3&excludeIds=9"));
        assert_eq!((f.start, f.limit, f.search.as_deref()), (1, 2, Some("prod")));
        assert_eq!(f.types, [1, 2, 5]);
        let e = |id, kind, name: &str, tags: Vec<i64>| Endpoint {
            id,
            name: name.into(),
            kind,
            url: String::new(),
            public_url: String::new(),
            group_id: 1,
            tag_ids: tags,
            status: 1,
            snapshots: vec![],
            user_access_policies: Default::default(),
            team_access_policies: Default::default(),
            security_settings: Default::default(),
            enable_gpu_management: false,
            gpus: vec![],
            edge: Default::default(),
        };
        assert!(f.keeps(&e(1, 1, "prod-a", vec![3, 4])));
        assert!(!f.keeps(&e(9, 1, "prod-b", vec![3])), "excluded");
        assert!(!f.keeps(&e(2, 1, "dev", vec![3])), "search");
        assert!(!f.keeps(&e(3, 6, "prod", vec![3])), "type");
        let all = EndpointFilter::parse(Some("tagIds=3&tagIds=4"));
        assert!(!all.keeps(&e(1, 1, "x", vec![3])));
        let any = EndpointFilter::parse(Some("tagIds=3&tagIds=4&tagsPartialMatch=true"));
        assert!(any.keeps(&e(1, 1, "x", vec![3])));
    }
}

/// `GET /api/roles`: the built-in roles (`Authorizations` lists our permission names).
pub async fn roles(_auth: Auth) -> Json<Vec<serde_json::Value>> {
    use crane_core::rbac::BuiltinRole;
    Json(
        BuiltinRole::ALL
            .iter()
            .map(|r| {
                let auths: serde_json::Map<String, serde_json::Value> =
                    r.permissions().iter().map(|p| (p.as_str().to_owned(), true.into())).collect();
                serde_json::json!({"Id": r.id(), "Name": r.name(), "Description": r.description(),
                    "Authorizations": auths, "Priority": r.priority()})
            })
            .collect(),
    )
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
struct BatchDelete {
    endpoints: Vec<BatchItem>,
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
struct BatchItem {
    id: i64,
}

/// `POST /api/endpoints/delete` and `DELETE /api/endpoints` with
/// `{"endpoints": [{"id": n}]}` (admin). Stops at the first failure.
pub async fn delete_batch(State(state): State<AppState>, auth: Auth, body: axum::body::Bytes) -> ApiResult<StatusCode> {
    auth.require_admin()?;
    let p: BatchDelete = super::error::parse_body(&body)?;
    for item in p.endpoints {
        delete(State(state.clone()), auth.clone(), Path(item.id)).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}
