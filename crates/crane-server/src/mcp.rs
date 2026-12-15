//! MCP server for user agents (ADR 0014).
//!
//! `/mcp` speaks the Model Context Protocol (Streamable HTTP, stateless). Every tool
//! calls our own HTTP API in process with the caller's credential, so authorization,
//! ownership, security settings and the activity log are exactly those of the API.

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use rmcp::ErrorData as McpError;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock as Content, Implementation, InitializeResult,
    ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool, ToolAnnotations,
};
use rmcp::service::{RequestContext, RoleServer};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use serde_json::{Map, Value, json};
use tower::ServiceExt;

use crate::state::AppState;

/// Marks requests a tool makes, for the activity log.
#[derive(Debug, Clone, Copy)]
pub struct McpOrigin;

const MAX_TAIL: u64 = 2000;
const DEFAULT_TAIL: u64 = 200;
/// Log output kept per call (the end of it).
const MAX_LOG_BYTES: usize = 256 * 1024;

/// The `/mcp` service: checks that a header credential is present (the UI cookie is not
/// accepted), then hands the request to the MCP transport.
pub fn router(state: AppState, api: Router) -> Router {
    let probe = api.clone();
    let service = StreamableHttpService::new(
        move || Ok(CraneMcp { api: api.clone() }),
        Arc::new(LocalSessionManager::default()),
        StreamableHttpServerConfig::default()
            .with_legacy_session_mode(false)
            .with_json_response(true)
            .with_sse_keep_alive(None)
            .disable_allowed_hosts(),
    );
    Router::new().route_service("/mcp", service).layer(axum::middleware::from_fn_with_state((state, probe), gate))
}

/// Checks the credential before any MCP exchange, so a client given a wrong key fails to
/// connect instead of connecting and failing on every tool.
async fn gate(
    axum::extract::State((state, api)): axum::extract::State<(AppState, Router)>,
    req: Request<Body>,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    if !state.runtime_settings().await.mcp_enabled.unwrap_or(true) {
        return (StatusCode::NOT_FOUND, "MCP is disabled on this server").into_response();
    }
    let unauthorized = |msg: &'static str| {
        let mut res = (StatusCode::UNAUTHORIZED, msg).into_response();
        res.headers_mut().insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        res
    };
    let cred = credential(req.headers());
    if cred.is_empty() {
        return unauthorized("An API key (X-API-Key) or bearer token is required");
    }
    if !authenticates(&api, &cred).await {
        return unauthorized("Invalid or expired API key or token");
    }
    next.run(req).await
}

/// Whether the API accepts `cred` (the same check every tool call goes through).
async fn authenticates(api: &Router, cred: &[(header::HeaderName, HeaderValue)]) -> bool {
    use tower::ServiceExt;
    let mut req = Request::builder().method(Method::GET).uri("/api/users/me");
    for (n, v) in cred {
        req = req.header(n, v);
    }
    let Ok(req) = req.body(Body::empty()) else { return false };
    match api.clone().oneshot(req).await {
        Ok(res) => res.status() != StatusCode::UNAUTHORIZED && res.status() != StatusCode::FORBIDDEN,
        Err(_) => false,
    }
}

/// The headers that authenticate the caller: `Authorization` and `X-API-Key`.
fn credential(h: &HeaderMap) -> Vec<(header::HeaderName, HeaderValue)> {
    [header::AUTHORIZATION, header::HeaderName::from_static("x-api-key")]
        .into_iter()
        .filter_map(|n| h.get(&n).cloned().map(|v| (n, v)))
        .collect()
}

#[derive(Clone)]
struct CraneMcp {
    api: Router,
}

/// A tool failure shown to the agent (not a protocol error).
struct ToolError(String);

impl<E: std::fmt::Display> From<E> for ToolError {
    fn from(e: E) -> Self {
        ToolError(e.to_string())
    }
}

type ToolResult = Result<String, ToolError>;

struct Caller {
    headers: Vec<(header::HeaderName, HeaderValue)>,
}

impl CraneMcp {
    async fn call(
        &self,
        c: &Caller,
        method: Method,
        path: &str,
        body: Option<Value>,
        ct: Option<&str>,
    ) -> Result<Vec<u8>, ToolError> {
        let mut req = Request::builder().method(method).uri(path);
        for (n, v) in &c.headers {
            req = req.header(n, v);
        }
        let body = match body {
            Some(b) => {
                req = req.header(header::CONTENT_TYPE, ct.unwrap_or("application/json"));
                Body::from(serde_json::to_vec(&b)?)
            }
            None => Body::empty(),
        };
        let mut req = req.body(body)?;
        req.extensions_mut().insert(McpOrigin);
        let Ok(res) = self.api.clone().oneshot(req).await;
        let status = res.status();
        let bytes = res.into_body().collect().await.map_err(|e| ToolError(e.to_string()))?.to_bytes().to_vec();
        if !status.is_success() {
            let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
            let msg = [v.get("message"), v.get("details")]
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(": ");
            let msg = if msg.is_empty() { String::from_utf8_lossy(&bytes).chars().take(500).collect() } else { msg };
            return Err(ToolError(format!("{} {msg}", status.as_u16())));
        }
        Ok(bytes)
    }

    async fn get(&self, c: &Caller, path: &str) -> Result<Value, ToolError> {
        let b = self.call(c, Method::GET, path, None, None).await?;
        Ok(serde_json::from_slice(&b)?)
    }

    async fn send(&self, c: &Caller, method: Method, path: &str, body: Option<Value>) -> Result<Value, ToolError> {
        let b = self.call(c, method, path, body, None).await?;
        Ok(serde_json::from_slice(&b).unwrap_or(Value::Null))
    }

    /// Whether the caller may use management tools: the global cap, a grant for the
    /// user, one of their teams or their role (ADR 0014). Errors count as no.
    async fn writes_enabled(&self, c: &Caller) -> bool {
        match self.get(c, "/api/crane/mcp/write-access").await {
            Ok(v) => v["allowed"] == true,
            Err(_) => false,
        }
    }
}

// --- arguments ---------------------------------------------------------------------------

struct Args(Map<String, Value>);

impl Args {
    fn str(&self, k: &str) -> Result<String, ToolError> {
        self.opt_str(k).ok_or_else(|| ToolError(format!("argument '{k}' is required")))
    }
    fn opt_str(&self, k: &str) -> Option<String> {
        match self.0.get(k) {
            Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
            Some(Value::Number(n)) => Some(n.to_string()),
            _ => None,
        }
    }
    fn int(&self, k: &str) -> Result<i64, ToolError> {
        self.opt_int(k).ok_or_else(|| ToolError(format!("argument '{k}' must be an integer")))
    }
    fn opt_int(&self, k: &str) -> Option<i64> {
        match self.0.get(k) {
            Some(Value::Number(n)) => n.as_i64(),
            Some(Value::String(s)) => s.parse().ok(),
            _ => None,
        }
    }
    fn bool(&self, k: &str, default: bool) -> bool {
        match self.0.get(k) {
            Some(Value::Bool(b)) => *b,
            Some(Value::String(s)) => s == "true",
            _ => default,
        }
    }
    fn tail(&self) -> u64 {
        self.opt_int("tail").map(|t| t.clamp(1, MAX_TAIL as i64) as u64).unwrap_or(DEFAULT_TAIL)
    }
}

fn enc(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// Path segment check for names the agent passes (container, namespace, pod...).
fn seg(s: &str) -> Result<String, ToolError> {
    if s.is_empty() || s.contains('/') || s == "." || s == ".." {
        return Err(ToolError(format!("invalid name '{s}'")));
    }
    Ok(enc(s))
}

fn short(id: &str) -> String {
    id.trim_start_matches("sha256:").chars().take(12).collect()
}

fn pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default()
}

/// Docker logs without TTY come multiplexed (8-byte frame headers); TTY logs are raw.
fn demux(b: &[u8]) -> String {
    let framed = b.len() >= 8 && matches!(b[0], 0..=2) && b[1..4] == [0, 0, 0];
    if !framed {
        return String::from_utf8_lossy(b).into_owned();
    }
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i + 8 <= b.len() {
        let len = u32::from_be_bytes([b[i + 4], b[i + 5], b[i + 6], b[i + 7]]) as usize;
        let end = (i + 8 + len).min(b.len());
        out.extend_from_slice(&b[i + 8..end]);
        i = end;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn keep_end(s: String) -> String {
    if s.len() <= MAX_LOG_BYTES {
        return if s.is_empty() { "(no log lines)".into() } else { s };
    }
    let mut start = s.len() - MAX_LOG_BYTES;
    while !s.is_char_boundary(start) {
        start += 1;
    }
    format!("[earlier output truncated]\n{}", &s[start..])
}

/// `since` as Docker accepts it: unix seconds, or a relative `30s`, `15m`, `2h`, `1d`.
fn since_secs(s: &str) -> Result<i64, ToolError> {
    if let Ok(n) = s.parse::<i64>() {
        return Ok(n);
    }
    let (num, unit) = s.split_at(s.len().saturating_sub(1));
    let n: i64 = num.parse().map_err(|_| ToolError(format!("invalid since '{s}'")))?;
    let mult = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 3600,
        "d" => 86400,
        _ => return Err(ToolError(format!("invalid since '{s}'"))),
    };
    let now =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    Ok(now - n * mult)
}

fn env_type(t: i64) -> &'static str {
    match t {
        1 => "docker",
        2 | 4 => "docker-agent",
        5 => "kubernetes",
        6 | 7 => "kubernetes-agent",
        _ => "other",
    }
}

fn docker(env: i64, rest: &str) -> String {
    format!("/api/endpoints/{env}/docker{rest}")
}

fn kube(env: i64, rest: &str) -> String {
    format!("/api/endpoints/{env}/kubernetes{rest}")
}

// --- tool table --------------------------------------------------------------------------

struct Def {
    name: &'static str,
    description: &'static str,
    schema: fn() -> Value,
    write: bool,
    destructive: bool,
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required})
}

fn p_env() -> Value {
    json!({"type": "integer", "description": "Environment id (see list_environments)"})
}

fn p_tail() -> Value {
    json!({"type": "integer", "description": "Last N lines (default 200, max 2000)"})
}

const TOOLS: &[Def] = &[
    Def {
        name: "list_environments",
        description: "List the Docker, Swarm and Kubernetes environments you can access, with their status.",
        schema: || obj(json!({}), &[]),
        write: false,
        destructive: false,
    },
    Def {
        name: "list_notifications",
        description: "Recent events you can see (environments going down or coming back, failed stack \
                      deployments and auto-updates, failed backups), newest first. Does not mark them read.",
        schema: || {
            obj(
                json!({"unread_only": {"type": "boolean", "description": "Only events you have not read in the UI"},
                    "min_level": {"type": "string", "enum": ["info", "warning", "error"], "description": "Lowest level to include"},
                    "limit": {"type": "integer", "description": "How many (default 50, max 200)"}}),
                &[],
            )
        },
        write: false,
        destructive: false,
    },
    Def {
        name: "environment_status",
        description: "Latest status snapshot of one environment (counts of containers, images, volumes, nodes...).",
        schema: || obj(json!({"environment_id": p_env()}), &["environment_id"]),
        write: false,
        destructive: false,
    },
    Def {
        name: "list_containers",
        description: "List containers of a Docker environment (running and stopped).",
        schema: || {
            obj(
                json!({"environment_id": p_env(),
                    "running_only": {"type": "boolean", "description": "Only running containers"},
                    "filter": {"type": "string", "description": "Substring of the name, image or stack"}}),
                &["environment_id"],
            )
        },
        write: false,
        destructive: false,
    },
    Def {
        name: "inspect_container",
        description: "Details of one container: state, health, restarts, image, ports, mounts, networks (environment variable names only).",
        schema: || {
            obj(
                json!({"environment_id": p_env(), "container": {"type": "string", "description": "Container id or name"}}),
                &["environment_id", "container"],
            )
        },
        write: false,
        destructive: false,
    },
    Def {
        name: "container_logs",
        description: "Recent logs of a container.",
        schema: || {
            obj(
                json!({"environment_id": p_env(), "container": {"type": "string"}, "tail": p_tail(),
                    "since": {"type": "string", "description": "Unix seconds or relative: 30s, 15m, 2h, 1d"},
                    "timestamps": {"type": "boolean"}}),
                &["environment_id", "container"],
            )
        },
        write: false,
        destructive: false,
    },
    Def {
        name: "container_stats",
        description: "One sample of CPU, memory and network usage of a running container.",
        schema: || {
            obj(json!({"environment_id": p_env(), "container": {"type": "string"}}), &["environment_id", "container"])
        },
        write: false,
        destructive: false,
    },
    Def {
        name: "list_services",
        description: "List Swarm services with desired and running replicas.",
        schema: || obj(json!({"environment_id": p_env()}), &["environment_id"]),
        write: false,
        destructive: false,
    },
    Def {
        name: "service_logs",
        description: "Recent logs of a Swarm service (all its tasks).",
        schema: || {
            obj(
                json!({"environment_id": p_env(), "service": {"type": "string", "description": "Service id or name"}, "tail": p_tail(),
                    "since": {"type": "string"}}),
                &["environment_id", "service"],
            )
        },
        write: false,
        destructive: false,
    },
    Def {
        name: "list_stacks",
        description: "List stacks (compose, Swarm and Kubernetes), optionally of one environment.",
        schema: || obj(json!({"environment_id": p_env()}), &[]),
        write: false,
        destructive: false,
    },
    Def {
        name: "get_stack_file",
        description: "The compose file or Kubernetes manifest of a stack.",
        schema: || obj(json!({"stack_id": {"type": "integer"}}), &["stack_id"]),
        write: false,
        destructive: false,
    },
    Def {
        name: "list_pods",
        description: "List Kubernetes pods with phase, readiness, restarts, node, and each container's image and running image digest.",
        schema: || {
            obj(
                json!({"environment_id": p_env(), "namespace": {"type": "string", "description": "Omit for all namespaces you can access"}}),
                &["environment_id"],
            )
        },
        write: false,
        destructive: false,
    },
    Def {
        name: "pod_logs",
        description: "Recent logs of a Kubernetes pod container.",
        schema: || {
            obj(
                json!({"environment_id": p_env(), "namespace": {"type": "string"}, "pod": {"type": "string"},
                    "container": {"type": "string", "description": "Needed when the pod has several containers"},
                    "tail": p_tail(), "since_seconds": {"type": "integer"},
                    "previous": {"type": "boolean", "description": "Logs of the previous (crashed) instance"}}),
                &["environment_id", "namespace", "pod"],
            )
        },
        write: false,
        destructive: false,
    },
    Def {
        name: "list_workloads",
        description: "List Kubernetes deployments, statefulsets and daemonsets with ready/desired replicas and images.",
        schema: || obj(json!({"environment_id": p_env(), "namespace": {"type": "string"}}), &["environment_id"]),
        write: false,
        destructive: false,
    },
    Def {
        name: "kubernetes_events",
        description: "Recent Kubernetes events, newest first.",
        schema: || {
            obj(
                json!({"environment_id": p_env(), "namespace": {"type": "string"},
                    "warnings_only": {"type": "boolean"}, "limit": {"type": "integer", "description": "Default 50"}}),
                &["environment_id"],
            )
        },
        write: false,
        destructive: false,
    },
    Def {
        name: "list_helm_releases",
        description: "List Helm releases of a Kubernetes environment.",
        schema: || obj(json!({"environment_id": p_env(), "namespace": {"type": "string"}}), &["environment_id"]),
        write: false,
        destructive: false,
    },
    Def {
        name: "container_action",
        description: "Start, stop, restart, kill, pause or unpause a container.",
        schema: || {
            obj(
                json!({"environment_id": p_env(), "container": {"type": "string"},
                    "action": {"type": "string", "enum": ["start", "stop", "restart", "kill", "pause", "unpause"]}}),
                &["environment_id", "container", "action"],
            )
        },
        write: true,
        destructive: false,
    },
    Def {
        name: "remove_container",
        description: "Remove a container (force also removes a running one). Its anonymous volumes are kept.",
        schema: || {
            obj(
                json!({"environment_id": p_env(), "container": {"type": "string"}, "force": {"type": "boolean"}}),
                &["environment_id", "container"],
            )
        },
        write: true,
        destructive: true,
    },
    Def {
        name: "stack_action",
        description: "Start, stop or redeploy a stack (git stacks pull their repository again).",
        schema: || {
            obj(
                json!({"stack_id": {"type": "integer"}, "action": {"type": "string", "enum": ["start", "stop", "redeploy"]},
                    "pull_image": {"type": "boolean", "description": "Redeploy: pull images again"}}),
                &["stack_id", "action"],
            )
        },
        write: true,
        destructive: false,
    },
    Def {
        name: "service_update",
        description: "Redeploy the tasks of a Swarm service, pulling its image again by default.",
        schema: || {
            obj(
                json!({"environment_id": p_env(), "service": {"type": "string"}, "pull_image": {"type": "boolean"}}),
                &["environment_id", "service"],
            )
        },
        write: true,
        destructive: false,
    },
    Def {
        name: "scale_service",
        description: "Set the replica count of a replicated Swarm service.",
        schema: || {
            obj(
                json!({"environment_id": p_env(), "service": {"type": "string"}, "replicas": {"type": "integer", "minimum": 0}}),
                &["environment_id", "service", "replicas"],
            )
        },
        write: true,
        destructive: false,
    },
    Def {
        name: "scale_workload",
        description: "Set the replica count of a Kubernetes deployment or statefulset.",
        schema: || {
            obj(
                json!({"environment_id": p_env(), "namespace": {"type": "string"}, "name": {"type": "string"},
                    "kind": {"type": "string", "enum": ["deployment", "statefulset"]}, "replicas": {"type": "integer", "minimum": 0}}),
                &["environment_id", "namespace", "name", "kind", "replicas"],
            )
        },
        write: true,
        destructive: false,
    },
    Def {
        name: "restart_workload",
        description: "Rolling restart of a Kubernetes deployment, statefulset or daemonset.",
        schema: || {
            obj(
                json!({"environment_id": p_env(), "namespace": {"type": "string"}, "name": {"type": "string"},
                    "kind": {"type": "string", "enum": ["deployment", "statefulset", "daemonset"]}}),
                &["environment_id", "namespace", "name", "kind"],
            )
        },
        write: true,
        destructive: false,
    },
    Def {
        name: "delete_pod",
        description: "Delete a Kubernetes pod (its controller, if any, creates a new one).",
        schema: || {
            obj(
                json!({"environment_id": p_env(), "namespace": {"type": "string"}, "pod": {"type": "string"}}),
                &["environment_id", "namespace", "pod"],
            )
        },
        write: true,
        destructive: true,
    },
];

fn tool(d: &Def) -> Tool {
    let schema = match (d.schema)() {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    let mut t = Tool::new(d.name, d.description, Arc::new(schema));
    let a = ToolAnnotations::new().read_only(!d.write).destructive(d.destructive).idempotent(!d.write);
    t.annotations = Some(a);
    t
}

impl rmcp::ServerHandler for CraneMcp {
    fn get_info(&self) -> ServerConfig {
        InitializeResult::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("container-crane", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "container-crane manages Docker, Swarm and Kubernetes environments. Start with \
                 list_environments to get environment ids. You act with the rights of the user \
                 whose API key or token you use.",
            )
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        let headers =
            context.extensions.get::<axum::http::request::Parts>().map(|p| credential(&p.headers)).unwrap_or_default();
        let writes = self.writes_enabled(&Caller { headers }).await;
        let tools = TOOLS.iter().filter(|d| writes || !d.write).map(tool).collect();
        Ok(ListToolsResult { tools, ..Default::default() })
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let headers =
            context.extensions.get::<axum::http::request::Parts>().map(|p| credential(&p.headers)).unwrap_or_default();
        let caller = Caller { headers };
        let Some(def) = TOOLS.iter().find(|d| d.name == request.name) else {
            return Err(McpError::invalid_params(format!("unknown tool {}", request.name), None));
        };
        if def.write && !self.writes_enabled(&caller).await {
            return Ok(CallToolResponse::Complete(CallToolResult::error(vec![Content::text(
                "Management tools are not enabled for this user; an administrator can grant them \
                 to the user, one of their teams or their role",
            )])));
        }
        let args = Args(request.arguments.unwrap_or_default());
        let out = self.dispatch(def.name, &caller, &args).await;
        Ok(CallToolResponse::Complete(match out {
            Ok(text) => CallToolResult::success(vec![Content::text(text)]),
            Err(ToolError(e)) => CallToolResult::error(vec![Content::text(e)]),
        }))
    }
}

impl CraneMcp {
    async fn dispatch(&self, name: &str, c: &Caller, a: &Args) -> ToolResult {
        match name {
            "list_environments" => self.list_environments(c).await,
            "environment_status" => self.environment_status(c, a).await,
            "list_notifications" => self.list_notifications(c, a).await,
            "list_containers" => self.list_containers(c, a).await,
            "inspect_container" => self.inspect_container(c, a).await,
            "container_logs" => self.container_logs(c, a).await,
            "container_stats" => self.container_stats(c, a).await,
            "list_services" => self.list_services(c, a).await,
            "service_logs" => self.service_logs(c, a).await,
            "list_stacks" => self.list_stacks(c, a).await,
            "get_stack_file" => {
                let v = self.get(c, &format!("/api/stacks/{}/file", a.int("stack_id")?)).await?;
                Ok(v["StackFileContent"].as_str().unwrap_or_default().to_owned())
            }
            "list_pods" => self.list_pods(c, a).await,
            "pod_logs" => self.pod_logs(c, a).await,
            "list_workloads" => self.list_workloads(c, a).await,
            "kubernetes_events" => self.kubernetes_events(c, a).await,
            "list_helm_releases" => {
                let env = a.int("environment_id")?;
                let ns = a.opt_str("namespace").map(|n| format!("?namespace={}", enc(&n))).unwrap_or_default();
                Ok(pretty(&self.get(c, &kube(env, &format!("/helm{ns}"))).await?))
            }
            "container_action" => {
                let env = a.int("environment_id")?;
                let action = a.str("action")?;
                if !["start", "stop", "restart", "kill", "pause", "unpause"].contains(&action.as_str()) {
                    return Err(ToolError(format!("unknown action {action}")));
                }
                let ct = seg(&a.str("container")?)?;
                self.send(c, Method::POST, &docker(env, &format!("/containers/{ct}/{action}")), None).await?;
                Ok(format!("{action}: done"))
            }
            "remove_container" => {
                let env = a.int("environment_id")?;
                let ct = seg(&a.str("container")?)?;
                let force = if a.bool("force", false) { "?force=1" } else { "" };
                self.send(c, Method::DELETE, &docker(env, &format!("/containers/{ct}{force}")), None).await?;
                Ok("removed".into())
            }
            "stack_action" => self.stack_action(c, a).await,
            "service_update" => {
                let env = a.int("environment_id")?;
                let body = json!({"serviceID": a.str("service")?, "pullImage": a.bool("pull_image", true)});
                self.send(c, Method::PUT, &format!("/api/endpoints/{env}/forceupdateservice"), Some(body)).await?;
                Ok("service update started".into())
            }
            "scale_service" => self.scale_service(c, a).await,
            "scale_workload" => {
                let env = a.int("environment_id")?;
                let ns = seg(&a.str("namespace")?)?;
                let name = seg(&a.str("name")?)?;
                let kind = match a.str("kind")?.as_str() {
                    "deployment" => "deployments",
                    "statefulset" => "statefulsets",
                    k => return Err(ToolError(format!("cannot scale a {k}"))),
                };
                let replicas = a.int("replicas")?;
                if replicas < 0 {
                    return Err(ToolError("replicas must be >= 0".into()));
                }
                let path = kube(env, &format!("/apis/apps/v1/namespaces/{ns}/{kind}/{name}/scale"));
                let body = json!({"spec": {"replicas": replicas}});
                self.call(c, Method::PATCH, &path, Some(body), Some("application/merge-patch+json")).await?;
                Ok(format!("scaled to {replicas}"))
            }
            "restart_workload" => {
                let env = a.int("environment_id")?;
                let ns = seg(&a.str("namespace")?)?;
                let name = seg(&a.str("name")?)?;
                let kind = match a.str("kind")?.as_str() {
                    "deployment" => "deployments",
                    "statefulset" => "statefulsets",
                    "daemonset" => "daemonsets",
                    k => return Err(ToolError(format!("cannot restart a {k}"))),
                };
                let now = time::OffsetDateTime::now_utc().format(&time::format_description::well_known::Rfc3339)?;
                let body = json!({"spec": {"template": {"metadata": {"annotations": {"kubectl.kubernetes.io/restartedAt": now}}}}});
                let path = kube(env, &format!("/apis/apps/v1/namespaces/{ns}/{kind}/{name}"));
                self.call(c, Method::PATCH, &path, Some(body), Some("application/merge-patch+json")).await?;
                Ok("rolling restart started".into())
            }
            "delete_pod" => {
                let env = a.int("environment_id")?;
                let ns = seg(&a.str("namespace")?)?;
                let pod = seg(&a.str("pod")?)?;
                self.send(c, Method::DELETE, &kube(env, &format!("/api/v1/namespaces/{ns}/pods/{pod}")), None).await?;
                Ok("deleted".into())
            }
            other => Err(ToolError(format!("unknown tool {other}"))),
        }
    }

    async fn list_environments(&self, c: &Caller) -> ToolResult {
        let v = self.get(c, "/api/endpoints").await?;
        let out: Vec<Value> = v
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|e| {
                        json!({"id": e["Id"], "name": e["Name"], "type": env_type(e["Type"].as_i64().unwrap_or(0)),
                            "url": e["URL"], "status": if e["Status"] == 1 { "up" } else { "down" }})
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(pretty(&Value::Array(out)))
    }

    async fn list_notifications(&self, c: &Caller, a: &Args) -> ToolResult {
        let limit = a.opt_int("limit").unwrap_or(50).clamp(1, 200);
        let mut path = format!("/api/crane/notifications?limit={limit}");
        if a.bool("unread_only", false) {
            path.push_str("&unread=true");
        }
        if let Some(l) = a.opt_str("min_level") {
            if !["info", "warning", "error"].contains(&l.as_str()) {
                return Err(ToolError(format!("unknown level {l}")));
            }
            path.push_str(&format!("&level={l}"));
        }
        let v = self.get(c, &path).await?;
        let out: Vec<Value> = v
            .as_array()
            .into_iter()
            .flatten()
            .map(|n| {
                let time = n["time"]
                    .as_i64()
                    .and_then(|t| time::OffsetDateTime::from_unix_timestamp(t).ok())
                    .and_then(|t| t.format(&time::format_description::well_known::Rfc3339).ok());
                json!({"id": n["id"], "time": time, "level": n["level"], "kind": n["kind"], "title": n["title"],
                    "message": n["message"], "environment_id": n["environmentId"],
                    "environment": n["environmentName"], "read": n["read"]})
            })
            .collect();
        Ok(pretty(&Value::Array(out)))
    }

    async fn environment_status(&self, c: &Caller, a: &Args) -> ToolResult {
        let env = a.int("environment_id")?;
        let e = self.get(c, &format!("/api/endpoints/{env}")).await?;
        let mut snap = e["Snapshots"].get(0).cloned().unwrap_or(Value::Null);
        if let Some(o) = snap.as_object_mut() {
            o.retain(|k, _| !k.contains("Raw"));
        }
        Ok(pretty(&json!({
            "id": e["Id"], "name": e["Name"], "type": env_type(e["Type"].as_i64().unwrap_or(0)),
            "status": if e["Status"] == 1 { "up" } else { "down" }, "snapshot": snap
        })))
    }

    async fn list_containers(&self, c: &Caller, a: &Args) -> ToolResult {
        let env = a.int("environment_id")?;
        let all = if a.bool("running_only", false) { "" } else { "?all=1" };
        let v = self.get(c, &docker(env, &format!("/containers/json{all}"))).await?;
        let filter = a.opt_str("filter").map(|f| f.to_lowercase());
        let out: Vec<Value> = v
            .as_array()
            .into_iter()
            .flatten()
            .map(|x| {
                let name = x["Names"][0].as_str().unwrap_or_default().trim_start_matches('/').to_owned();
                json!({"id": short(x["Id"].as_str().unwrap_or_default()), "name": name, "image": x["Image"],
                    "state": x["State"], "status": x["Status"],
                    "stack": x["Labels"]["com.docker.compose.project"].as_str().or(x["Labels"]["com.docker.stack.namespace"].as_str())})
            })
            .filter(|x| {
                filter.as_ref().is_none_or(|f| {
                    ["name", "image", "stack"].iter().any(|k| x[*k].as_str().is_some_and(|s| s.to_lowercase().contains(f)))
                })
            })
            .collect();
        Ok(pretty(&Value::Array(out)))
    }

    async fn inspect_container(&self, c: &Caller, a: &Args) -> ToolResult {
        let env = a.int("environment_id")?;
        let ct = seg(&a.str("container")?)?;
        let x = self.get(c, &docker(env, &format!("/containers/{ct}/json"))).await?;
        let env_names: Vec<&str> = x["Config"]["Env"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|e| e.split('=').next().unwrap_or_default())
            .collect();
        let mounts: Vec<Value> = x["Mounts"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|m| json!({"type": m["Type"], "source": m["Name"].as_str().or(m["Source"].as_str()), "destination": m["Destination"], "rw": m["RW"]}))
            .collect();
        let networks: Vec<&String> =
            x["NetworkSettings"]["Networks"].as_object().map(|m| m.keys().collect()).unwrap_or_default();
        Ok(pretty(&json!({
            "id": short(x["Id"].as_str().unwrap_or_default()),
            "name": x["Name"].as_str().unwrap_or_default().trim_start_matches('/'),
            "image": x["Config"]["Image"], "created": x["Created"],
            "state": {"status": x["State"]["Status"], "running": x["State"]["Running"], "exit_code": x["State"]["ExitCode"],
                "error": x["State"]["Error"], "oom_killed": x["State"]["OOMKilled"], "started_at": x["State"]["StartedAt"],
                "finished_at": x["State"]["FinishedAt"], "health": x["State"]["Health"]["Status"]},
            "restart_count": x["RestartCount"], "restart_policy": x["HostConfig"]["RestartPolicy"]["Name"],
            "command": x["Config"]["Cmd"], "entrypoint": x["Config"]["Entrypoint"],
            "ports": x["NetworkSettings"]["Ports"], "mounts": mounts, "networks": networks,
            "env_names": env_names, "labels": x["Config"]["Labels"],
        })))
    }

    async fn container_logs(&self, c: &Caller, a: &Args) -> ToolResult {
        let env = a.int("environment_id")?;
        let ct = seg(&a.str("container")?)?;
        let mut q = format!("stdout=1&stderr=1&tail={}", a.tail());
        if let Some(s) = a.opt_str("since") {
            q.push_str(&format!("&since={}", since_secs(&s)?));
        }
        if a.bool("timestamps", false) {
            q.push_str("&timestamps=1");
        }
        let b = self.call(c, Method::GET, &docker(env, &format!("/containers/{ct}/logs?{q}")), None, None).await?;
        Ok(keep_end(demux(&b)))
    }

    async fn container_stats(&self, c: &Caller, a: &Args) -> ToolResult {
        let env = a.int("environment_id")?;
        let ct = seg(&a.str("container")?)?;
        let s = self.get(c, &docker(env, &format!("/containers/{ct}/stats?stream=false&one-shot=false"))).await?;
        let f = |p: &str| s.pointer(p).and_then(Value::as_f64).unwrap_or(0.0);
        let cpu_delta = f("/cpu_stats/cpu_usage/total_usage") - f("/precpu_stats/cpu_usage/total_usage");
        let sys_delta = f("/cpu_stats/system_cpu_usage") - f("/precpu_stats/system_cpu_usage");
        let cpus = s.pointer("/cpu_stats/online_cpus").and_then(Value::as_f64).unwrap_or(1.0);
        let cpu = if sys_delta > 0.0 { cpu_delta / sys_delta * cpus * 100.0 } else { 0.0 };
        let cache = s.pointer("/memory_stats/stats/inactive_file").and_then(Value::as_f64).unwrap_or(0.0);
        let mem = f("/memory_stats/usage") - cache;
        let (mut rx, mut tx) = (0.0, 0.0);
        for n in s["networks"].as_object().into_iter().flat_map(|m| m.values()) {
            rx += n["rx_bytes"].as_f64().unwrap_or(0.0);
            tx += n["tx_bytes"].as_f64().unwrap_or(0.0);
        }
        Ok(pretty(&json!({
            "cpu_percent": (cpu * 100.0).round() / 100.0,
            "memory_bytes": mem as i64, "memory_limit_bytes": f("/memory_stats/limit") as i64,
            "network_rx_bytes": rx as i64, "network_tx_bytes": tx as i64, "pids": s["pids_stats"]["current"],
        })))
    }

    async fn list_services(&self, c: &Caller, a: &Args) -> ToolResult {
        let env = a.int("environment_id")?;
        let services = self.get(c, &docker(env, "/services")).await?;
        let filter = enc(r#"{"desired-state":["running"]}"#);
        let tasks = self.get(c, &docker(env, &format!("/tasks?filters={filter}"))).await.unwrap_or(Value::Null);
        let out: Vec<Value> = services
            .as_array()
            .into_iter()
            .flatten()
            .map(|s| {
                let id = s["ID"].as_str().unwrap_or_default();
                let running = tasks
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|t| t["ServiceID"] == id && t["Status"]["State"] == "running")
                    .count();
                let mode = if s["Spec"]["Mode"].get("Global").is_some() { "global" } else { "replicated" };
                json!({"id": short(id), "name": s["Spec"]["Name"], "image": s["Spec"]["TaskTemplate"]["ContainerSpec"]["Image"],
                    "mode": mode, "desired": s["Spec"]["Mode"]["Replicated"]["Replicas"], "running": running,
                    "stack": s["Spec"]["Labels"]["com.docker.stack.namespace"], "updated": s["UpdatedAt"]})
            })
            .collect();
        Ok(pretty(&Value::Array(out)))
    }

    async fn service_logs(&self, c: &Caller, a: &Args) -> ToolResult {
        let env = a.int("environment_id")?;
        let svc = seg(&a.str("service")?)?;
        let mut q = format!("stdout=1&stderr=1&tail={}", a.tail());
        if let Some(s) = a.opt_str("since") {
            q.push_str(&format!("&since={}", since_secs(&s)?));
        }
        let b = self.call(c, Method::GET, &docker(env, &format!("/services/{svc}/logs?{q}")), None, None).await?;
        Ok(keep_end(demux(&b)))
    }

    async fn list_stacks(&self, c: &Caller, a: &Args) -> ToolResult {
        let v = self.get(c, "/api/stacks").await?;
        let env = a.opt_int("environment_id");
        let out: Vec<Value> = v
            .as_array()
            .into_iter()
            .flatten()
            .filter(|s| env.is_none_or(|e| s["EndpointId"].as_i64() == Some(e)))
            .map(|s| {
                let kind = match s["Type"].as_i64() {
                    Some(1) => "swarm",
                    Some(2) => "compose",
                    Some(3) => "kubernetes",
                    _ => "other",
                };
                json!({"id": s["Id"], "name": s["Name"], "type": kind, "environment_id": s["EndpointId"],
                    "status": if s["Status"] == 1 { "active" } else { "inactive" },
                    "git": s["GitConfig"].get("URL").map(|u| json!({"url": u, "ref": s["GitConfig"]["ReferenceName"]})),
                    "updated_by": s["UpdatedBy"], "update_date": s["UpdateDate"]})
            })
            .collect();
        Ok(pretty(&Value::Array(out)))
    }

    async fn stack_action(&self, c: &Caller, a: &Args) -> ToolResult {
        let id = a.int("stack_id")?;
        let action = a.str("action")?;
        let s = self.get(c, &format!("/api/stacks/{id}")).await?;
        let env = s["EndpointId"].as_i64().unwrap_or(0);
        match action.as_str() {
            "start" | "stop" => {
                self.send(c, Method::POST, &format!("/api/stacks/{id}/{action}?endpointId={env}"), None).await?;
            }
            "redeploy" => {
                let pull = a.bool("pull_image", false);
                if s["GitConfig"].is_object() {
                    let body = json!({"PullImage": pull, "Prune": false});
                    self.send(c, Method::PUT, &format!("/api/stacks/{id}/git/redeploy?endpointId={env}"), Some(body))
                        .await?;
                } else {
                    let body = json!({"Prune": false, "PullImage": pull});
                    self.send(c, Method::PUT, &format!("/api/stacks/{id}?endpointId={env}"), Some(body)).await?;
                }
            }
            other => return Err(ToolError(format!("unknown action {other}"))),
        }
        Ok(format!("{action}: started (check list_stacks for the status)"))
    }

    async fn scale_service(&self, c: &Caller, a: &Args) -> ToolResult {
        let env = a.int("environment_id")?;
        let svc = seg(&a.str("service")?)?;
        let replicas = a.int("replicas")?;
        if replicas < 0 {
            return Err(ToolError("replicas must be >= 0".into()));
        }
        let s = self.get(c, &docker(env, &format!("/services/{svc}"))).await?;
        let version = s["Version"]["Index"].as_i64().unwrap_or(0);
        let mut spec = s["Spec"].clone();
        if spec["Mode"].get("Replicated").is_none() {
            return Err(ToolError("only replicated services can be scaled".into()));
        }
        spec["Mode"]["Replicated"]["Replicas"] = json!(replicas);
        self.send(c, Method::POST, &docker(env, &format!("/services/{svc}/update?version={version}")), Some(spec))
            .await?;
        Ok(format!("scaled to {replicas}"))
    }

    async fn list_pods(&self, c: &Caller, a: &Args) -> ToolResult {
        let env = a.int("environment_id")?;
        let path = match a.opt_str("namespace") {
            Some(ns) => format!("/api/v1/namespaces/{}/pods", seg(&ns)?),
            None => "/api/v1/pods".into(),
        };
        let v = self.get(c, &kube(env, &path)).await?;
        let out: Vec<Value> = v["items"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|p| {
                let st = p["status"]["containerStatuses"].as_array().cloned().unwrap_or_default();
                let ready = st.iter().filter(|s| s["ready"] == true).count();
                let restarts: i64 = st.iter().filter_map(|s| s["restartCount"].as_i64()).sum();
                let waiting: Vec<&str> =
                    st.iter().filter_map(|s| s["state"]["waiting"]["reason"].as_str()).collect();
                // What runs: the image each container asks for and, once pulled, its digest.
                let containers: Vec<Value> = p["spec"]["containers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|ct| {
                        let digest = st.iter().find(|s| s["name"] == ct["name"]).map(|s| s["imageID"].clone());
                        json!({"name": ct["name"], "image": ct["image"], "image_id": digest.unwrap_or(Value::Null)})
                    })
                    .collect();
                json!({"namespace": p["metadata"]["namespace"], "name": p["metadata"]["name"], "phase": p["status"]["phase"],
                    "ready": format!("{ready}/{}", st.len()), "restarts": restarts, "waiting": waiting,
                    "node": p["spec"]["nodeName"], "started": p["status"]["startTime"], "containers": containers})
            })
            .collect();
        Ok(pretty(&Value::Array(out)))
    }

    async fn pod_logs(&self, c: &Caller, a: &Args) -> ToolResult {
        let env = a.int("environment_id")?;
        let ns = seg(&a.str("namespace")?)?;
        let pod = seg(&a.str("pod")?)?;
        let mut q = format!("tailLines={}", a.tail());
        if let Some(ct) = a.opt_str("container") {
            q.push_str(&format!("&container={}", enc(&ct)));
        }
        if let Some(s) = a.opt_int("since_seconds") {
            q.push_str(&format!("&sinceSeconds={}", s.max(1)));
        }
        if a.bool("previous", false) {
            q.push_str("&previous=true");
        }
        let b = self
            .call(c, Method::GET, &kube(env, &format!("/api/v1/namespaces/{ns}/pods/{pod}/log?{q}")), None, None)
            .await?;
        Ok(keep_end(String::from_utf8_lossy(&b).into_owned()))
    }

    async fn list_workloads(&self, c: &Caller, a: &Args) -> ToolResult {
        let env = a.int("environment_id")?;
        let ns = a.opt_str("namespace").map(|n| seg(&n)).transpose()?;
        let mut out = Vec::new();
        for kind in ["deployments", "statefulsets", "daemonsets"] {
            let path = match &ns {
                Some(n) => format!("/apis/apps/v1/namespaces/{n}/{kind}"),
                None => format!("/apis/apps/v1/{kind}"),
            };
            let v = self.get(c, &kube(env, &path)).await?;
            for w in v["items"].as_array().into_iter().flatten() {
                let (desired, ready) = if kind == "daemonsets" {
                    (w["status"]["desiredNumberScheduled"].clone(), w["status"]["numberReady"].clone())
                } else {
                    (w["spec"]["replicas"].clone(), w["status"]["readyReplicas"].clone())
                };
                let images: Vec<&Value> = w["spec"]["template"]["spec"]["containers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|c| &c["image"])
                    .collect();
                out.push(json!({"kind": kind.trim_end_matches('s'), "namespace": w["metadata"]["namespace"],
                    "name": w["metadata"]["name"], "desired": desired, "ready": if ready.is_null() { json!(0) } else { ready },
                    "images": images}));
            }
        }
        Ok(pretty(&Value::Array(out)))
    }

    async fn kubernetes_events(&self, c: &Caller, a: &Args) -> ToolResult {
        let env = a.int("environment_id")?;
        let path = match a.opt_str("namespace") {
            Some(ns) => format!("/api/v1/namespaces/{}/events", seg(&ns)?),
            None => "/api/v1/events".into(),
        };
        let v = self.get(c, &kube(env, &path)).await?;
        let warnings = a.bool("warnings_only", false);
        let limit = a.opt_int("limit").unwrap_or(50).clamp(1, 500) as usize;
        let time = |e: &Value| {
            e["lastTimestamp"]
                .as_str()
                .or(e["eventTime"].as_str())
                .or(e["metadata"]["creationTimestamp"].as_str())
                .unwrap_or_default()
                .to_owned()
        };
        let mut items: Vec<Value> = v["items"].as_array().cloned().unwrap_or_default();
        items.retain(|e| !warnings || e["type"] == "Warning");
        items.sort_by_key(|e| std::cmp::Reverse(time(e)));
        let out: Vec<Value> = items
            .iter()
            .take(limit)
            .map(|e| {
                json!({"time": time(e), "type": e["type"], "reason": e["reason"], "count": e["count"],
                    "object": format!("{}/{}", e["involvedObject"]["kind"].as_str().unwrap_or_default(), e["involvedObject"]["name"].as_str().unwrap_or_default()),
                    "namespace": e["metadata"]["namespace"], "message": e["message"]})
            })
            .collect();
        Ok(pretty(&Value::Array(out)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demuxes_docker_frames() {
        let mut b = vec![1, 0, 0, 0, 0, 0, 0, 6];
        b.extend_from_slice(b"hello\n");
        b.extend_from_slice(&[2, 0, 0, 0, 0, 0, 0, 4]);
        b.extend_from_slice(b"err\n");
        assert_eq!(demux(&b), "hello\nerr\n");
        assert_eq!(demux(b"plain tty output\n"), "plain tty output\n");
    }

    #[test]
    fn since_and_names() {
        assert_eq!(since_secs("1700000000").ok(), Some(1_700_000_000));
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
        assert!((since_secs("15m").ok().unwrap() - (now - 900)).abs() < 5);
        assert!(since_secs("15x").is_err());
        assert!(seg("../x").is_err() && seg("a/b").is_err() && seg("web-1").is_ok());
        assert!(keep_end("x".repeat(MAX_LOG_BYTES + 10)).starts_with("[earlier output truncated]"));
    }

    #[test]
    fn tool_table_is_valid() {
        let mut names = std::collections::HashSet::new();
        for d in TOOLS {
            assert!(names.insert(d.name), "duplicate {}", d.name);
            let s = (d.schema)();
            assert_eq!(s["type"], "object", "{}", d.name);
            for r in s["required"].as_array().unwrap() {
                assert!(s["properties"].get(r.as_str().unwrap()).is_some(), "{}: {r}", d.name);
            }
            assert!(!d.destructive || d.write, "{}", d.name);
        }
    }
}
