//! Shared application state.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Context;
use base64::Engine;
use crane_auth::jwt::JwtKeys;
use crane_auth::oauth::{Endpoints, Provider, ProviderKind};
use crane_auth::ratelimit::RateLimiter;
use crane_core::model::{Environment, EnvironmentKind, GlobalRole};
use crane_docker::agent::AgentSigner;
use crane_docker::engine::{EngineAddr, EngineClient, EngineTls, TlsMaterial};
use crane_store::crypto::SecretBox;
use crane_store::{NewUser, Store};

use crate::config::Config;

/// Why an async edge environment cannot be reached directly.
pub const ASYNC_EDGE: &str = "This edge agent runs in async mode: the server only sees its snapshots and sends it \
     queued commands (no direct connection)";

/// Settings an administrator changed through `PUT /api/settings` (overrides of the
/// command-line defaults), stored as one record.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RuntimeSettings {
    #[serde(default)]
    pub logo_url: Option<String>,
    #[serde(default)]
    pub snapshot_interval_secs: Option<u64>,
    #[serde(default)]
    pub session_secs: Option<u64>,
    #[serde(default)]
    pub templates_url: Option<String>,
    #[serde(default)]
    pub helm_repository_url: Option<String>,
    /// `/mcp` served (ADR 0014); default true.
    #[serde(default)]
    pub mcp_enabled: Option<bool>,
    /// MCP management tools offered; default true.
    #[serde(default)]
    pub mcp_write_tools: Option<bool>,
    /// Plain HTTP listener started (`/api/ssl`); default true. Applied on the next start.
    #[serde(default)]
    pub http_enabled: Option<bool>,
    /// `AuthenticationMethod`: 1 internal (default) or 2 LDAP (ADR 0006).
    #[serde(default)]
    pub authentication_method: Option<i64>,
}

pub(crate) const RUNTIME_SETTINGS: &str = "runtime_settings";

/// State shared by every handler.
#[derive(Clone)]
pub struct AppState {
    inner: Arc<Inner>,
}

struct Inner {
    config: Config,
    store: Store,
    secrets: SecretBox,
    jwt: JwtKeys,
    login_limiter: RateLimiter,
    setup_token: Option<String>,
    providers: Vec<Provider>,
    http: reqwest::Client,
    engines: Mutex<HashMap<i64, (String, EngineClient<axum::body::Body>)>>,
    kube_clients: tokio::sync::Mutex<HashMap<i64, kube::Client>>,
    busy_stacks: Mutex<HashSet<i64>>,
    instance_id: String,
    agent: AgentSigner,
    tunnels: crate::tunnel::Tunnels,
    started: Instant,
    /// Set when the process should exit to be restarted (a staged restore).
    restart: tokio::sync::watch::Sender<bool>,
    templates_cache: tokio::sync::Mutex<Option<(Instant, String, Arc<serde_json::Value>)>>,
    /// The running HTTPS listener's configuration, reloaded when a certificate is uploaded.
    https: Mutex<Option<axum_server::tls_rustls::RustlsConfig>>,
    oidc_endpoints: tokio::sync::Mutex<Option<(Instant, crane_auth::oauth::Endpoints)>>,
    /// Held while a backup to S3 runs (one at a time).
    s3_backup: tokio::sync::Mutex<()>,
}

impl std::fmt::Debug for AppState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppState").field("instance_id", &self.inner.instance_id).finish_non_exhaustive()
    }
}

impl AppState {
    /// Builds the state from already opened parts (also used by tests).
    pub async fn from_parts(config: Config, store: Store, secrets: SecretBox) -> anyhow::Result<Self> {
        let instance_id = instance_id(&store).await?;
        let agent = agent_signer(&store, &secrets).await?;
        let tunnels = crate::tunnel::Tunnels::new(
            tunnel_host_key(&store, &secrets).await?,
            crate::tunnel::Limits {
                idle: Duration::from_secs(config.edge_tunnel_idle.max(1)),
                handshake: Duration::from_secs(config.tunnel_handshake_timeout.max(1)),
                max_connections: config.tunnel_max_connections.max(1),
                max_per_ip: config.tunnel_max_per_ip.max(1),
            },
        );
        let jwt = JwtKeys::new(&jwt_key(&store, &secrets).await?, config.session_timeout)?;
        bootstrap_admin(&config, &store).await?;
        let setup_token = if config.no_setup_token || store.count_admins().await? > 0 {
            None
        } else {
            let t = crane_auth::random_token();
            tracing::warn!(
                setup_token = %t,
                window_secs = config.setup_window,
                "no administrator yet: create one with this setup token (X-Setup-Token) before the window closes"
            );
            Some(t)
        };
        let providers = providers(&config);
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(15))
            .user_agent(concat!("container-crane/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Self {
            inner: Arc::new(Inner {
                config,
                store,
                secrets,
                jwt,
                login_limiter: RateLimiter::new(10, 0.2),
                setup_token,
                providers,
                http,
                engines: Mutex::new(HashMap::new()),
                kube_clients: tokio::sync::Mutex::new(HashMap::new()),
                busy_stacks: Mutex::new(HashSet::new()),
                instance_id,
                agent,
                tunnels,
                started: Instant::now(),
                restart: tokio::sync::watch::channel(false).0,
                templates_cache: tokio::sync::Mutex::new(None),
                https: Mutex::new(None),
                oidc_endpoints: tokio::sync::Mutex::new(None),
                s3_backup: tokio::sync::Mutex::new(()),
            }),
        })
    }

    /// Opens the data directory: database (with migrations), secret key, instance id.
    pub async fn open(config: Config) -> anyhow::Result<Self> {
        let data = &config.data;
        std::fs::create_dir_all(data).with_context(|| format!("creating data directory {}", data.display()))?;
        crate::backup::apply_pending(data).context("applying the staged restore")?;
        let store = Store::open(&data.join("crane.db")).await.context("opening database")?;
        let key_path = config.secret_key_file.clone().unwrap_or_else(|| data.join("secret.key"));
        let secrets = SecretBox::load_or_create(&key_path)
            .with_context(|| format!("loading secret key {}", key_path.display()))?;
        if let Some(dir) = &config.import_portainer {
            crate::import::run(&store, &secrets, data, dir, config.import_key_file.as_deref())
                .await
                .context("importing the existing data store")?;
        } else if let Some(url) = &config.import_from_url {
            crate::import::run_api(&store, &secrets, data, &config, url).await.context("importing through the API")?;
        }
        Self::from_parts(config, store, secrets).await
    }

    pub fn config(&self) -> &Config {
        &self.inner.config
    }

    pub fn store(&self) -> &Store {
        &self.inner.store
    }

    pub fn secrets(&self) -> &SecretBox {
        &self.inner.secrets
    }

    pub fn jwt(&self) -> &JwtKeys {
        &self.inner.jwt
    }

    pub async fn runtime_settings(&self) -> RuntimeSettings {
        match self.store().setting::<RuntimeSettings>(RUNTIME_SETTINGS).await {
            Ok(s) => s.unwrap_or_default(),
            Err(e) => {
                tracing::warn!(error = %e, "reading runtime settings failed; using defaults");
                RuntimeSettings::default()
            }
        }
    }

    /// Effective app templates URL (setting, else `--templates`).
    pub async fn templates_url(&self) -> String {
        self.runtime_settings().await.templates_url.unwrap_or_else(|| self.config().templates_url.clone())
    }

    /// Effective global Helm repository (setting, else `--helm-repository`).
    pub async fn helm_repository(&self) -> String {
        self.runtime_settings().await.helm_repository_url.unwrap_or_else(|| self.config().helm_repository.clone())
    }

    /// Cache of the app templates document: `(fetched at, url, document)`.
    pub(crate) fn templates_cache(&self) -> &tokio::sync::Mutex<Option<(Instant, String, Arc<serde_json::Value>)>> {
        &self.inner.templates_cache
    }

    pub async fn set_runtime_settings(&self, s: &RuntimeSettings) -> anyhow::Result<()> {
        Ok(self.store().set_setting(RUNTIME_SETTINGS, s).await?)
    }

    /// Session lifetime: the administrator's setting, else `--session-ttl`-style default.
    pub async fn session_secs(&self) -> u64 {
        self.runtime_settings().await.session_secs.unwrap_or_else(|| self.jwt().lifetime_secs())
    }

    /// Snapshot interval in seconds (0 = disabled).
    pub async fn snapshot_interval(&self) -> u64 {
        self.runtime_settings().await.snapshot_interval_secs.unwrap_or(self.config().snapshot_interval)
    }

    /// Issues a session token with the current session lifetime.
    pub async fn issue_session(&self, user: &crane_core::model::User) -> anyhow::Result<String> {
        Ok(self.jwt().issue_for(user, now_unix(), self.session_secs().await)?)
    }

    pub fn login_limiter(&self) -> &RateLimiter {
        &self.inner.login_limiter
    }

    pub fn setup_token(&self) -> Option<&str> {
        self.inner.setup_token.as_deref()
    }

    /// Whether the first-administrator window is still open.
    /// Asks the server to exit so that its supervisor starts it again.
    pub fn request_restart(&self) {
        self.inner.restart.send_replace(true);
    }

    /// Resolves once a restart has been requested.
    pub async fn restart_requested(&self) {
        let mut rx = self.inner.restart.subscribe();
        let _ = rx.wait_for(|v| *v).await;
    }

    /// Held while a backup to S3 runs.
    pub fn s3_backup_lock(&self) -> &tokio::sync::Mutex<()> {
        &self.inner.s3_backup
    }

    pub fn setup_window_open(&self) -> bool {
        self.inner.started.elapsed().as_secs() < self.inner.config.setup_window
    }

    /// Configured SSO providers.
    pub fn providers(&self) -> &[Provider] {
        &self.inner.providers
    }

    pub fn provider(&self, kind: ProviderKind) -> Option<&Provider> {
        self.inner.providers.iter().find(|p| p.kind == kind)
    }

    /// A provider ready to use: the generic OpenID Connect one gets its endpoints from
    /// the issuer's discovery document (cached for an hour).
    pub async fn ready_provider(&self, kind: ProviderKind) -> anyhow::Result<Provider> {
        let mut p = self.provider(kind).cloned().ok_or_else(|| anyhow::anyhow!("provider not configured"))?;
        if kind != ProviderKind::Oidc {
            return Ok(p);
        }
        {
            let cache = self.inner.oidc_endpoints.lock().await;
            if let Some((at, e)) = cache.as_ref()
                && at.elapsed() < Duration::from_secs(3600)
            {
                p.endpoints = e.clone();
                return Ok(p);
            }
        }
        let e = crane_auth::oauth::discover(self.http(), &p.endpoints.api_or_issuer).await?;
        *self.inner.oidc_endpoints.lock().await = Some((Instant::now(), e.clone()));
        p.endpoints = e;
        Ok(p)
    }

    /// TLS material of a Docker environment, if it has any (decrypted).
    pub async fn engine_tls(&self, env: &Environment) -> anyhow::Result<Option<TlsMaterial>> {
        let Some(sid) = self.store().environment_config(env.id).await?["tls_secret"].as_i64() else {
            return Ok(None);
        };
        let plain = self.secrets().decrypt(&self.store().secret(sid).await?)?;
        Ok(Some(serde_json::from_slice(&plain)?))
    }

    /// Pooled HTTP client for a Docker environment (re-created when its URL or TLS
    /// settings change).
    pub async fn engine(&self, env: &Environment) -> anyhow::Result<(EngineClient<axum::body::Body>, EngineAddr)> {
        let mut config = self.store().environment_config(env.id).await?;
        if env.kind.is_edge() && config["edge_async"] == true {
            anyhow::bail!(ASYNC_EDGE);
        }
        let addr = if env.kind.is_edge() {
            let port = self.inner.tunnels.local_port(env.id, self.edge_wait(&config)).await?;
            EngineAddr::Tcp { host: "127.0.0.1".into(), port }
        } else {
            EngineAddr::parse(&env.url)?
        };
        let key = format!("{}|{:?}|{}", env.url, addr, config);
        if let Some((k, c)) = self.inner.engines.lock().unwrap_or_else(|e| e.into_inner()).get(&env.id)
            && *k == key
        {
            return Ok((c.clone(), addr));
        }
        let c = if env.kind == EnvironmentKind::DockerAgent {
            self.agent_engine(env, &addr, &mut config).await?
        } else if env.kind == EnvironmentKind::DockerEdgeAgent {
            self.edge_engine(&addr)?
        } else {
            let tls = match (&addr, self.engine_tls(env).await?) {
                (EngineAddr::Tcp { host, .. }, Some(m)) => Some(EngineTls::new(&m, host)?),
                _ => None,
            };
            crane_docker::engine::client(&addr, tls)
        };
        let key = format!("{}|{:?}|{}", env.url, addr, config);
        self.inner.engines.lock().unwrap_or_else(|e| e.into_inner()).insert(env.id, (key, c.clone()));
        Ok((c, addr))
    }

    /// Signed client to an agent, pinning its certificate on first contact when the
    /// environment has no pin yet (imported environments). Updates `config` in place.
    async fn agent_engine<B>(
        &self,
        env: &Environment,
        addr: &EngineAddr,
        config: &mut serde_json::Value,
    ) -> anyhow::Result<EngineClient<B>>
    where
        B: hyper::body::Body + Send + 'static + Unpin,
        B::Data: Send,
        B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
    {
        let EngineAddr::Tcp { host, port } = addr else { anyhow::bail!("agent URL must be tcp://host:port") };
        let pin = match config["agent_cert_sha256"].as_str() {
            Some(p) => p.to_owned(),
            None => {
                let p = crane_docker::agent::fetch_certificate_sha256(host, *port).await?;
                if !config.is_object() {
                    *config = serde_json::json!({});
                }
                config["agent_cert_sha256"] = p.clone().into();
                self.store().set_environment_config(env.id, config).await?;
                tracing::info!(environment = env.id, sha256 = %p, "pinned agent certificate");
                p
            }
        };
        let headers = self.agent_headers()?;
        Ok(crane_docker::engine::client(addr, Some(EngineTls::pinned(&pin, host)?)).with_headers(headers))
    }

    /// Signed client to an edge agent: plain HTTP to the loopback end of its tunnel (the
    /// tunnel itself is encrypted and pinned by the agent).
    fn edge_engine<B>(&self, addr: &EngineAddr) -> anyhow::Result<EngineClient<B>>
    where
        B: hyper::body::Body + Send + 'static + Unpin,
        B::Data: Send,
        B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
    {
        Ok(crane_docker::engine::client(addr, None).with_headers(self.agent_headers()?))
    }

    fn agent_headers(&self) -> anyhow::Result<Vec<(axum::http::HeaderName, axum::http::HeaderValue)>> {
        self.inner
            .agent
            .headers(self.config().agent_secret.as_deref())?
            .into_iter()
            .map(|(k, v)| {
                Ok((axum::http::HeaderName::from_bytes(k.as_bytes())?, axum::http::HeaderValue::try_from(v)?))
            })
            .collect()
    }

    /// How long a request waits for an edge tunnel to open: a few poll intervals.
    fn edge_wait(&self, config: &serde_json::Value) -> Duration {
        let checkin = config["edge_checkin_interval"].as_u64().unwrap_or(self.config().edge_checkin_interval);
        Duration::from_secs((checkin * 3 + 20).min(120))
    }

    /// Edge tunnels (ADR 0010).
    pub fn tunnels(&self) -> &crate::tunnel::Tunnels {
        &self.inner.tunnels
    }

    /// Kubernetes client that reaches the API server through a standard agent: requests
    /// go to `<agent>/kubernetes/...`, signed and over the pinned TLS connection; the
    /// agent authenticates to the API server with its own service account.
    async fn agent_kube_client(&self, env: &Environment) -> anyhow::Result<kube::Client> {
        let mut config = self.store().environment_config(env.id).await?;
        if env.kind.is_edge() && config["edge_async"] == true {
            anyhow::bail!(ASYNC_EDGE);
        }
        let (addr, engine): (EngineAddr, EngineClient<kube::client::Body>) = if env.kind.is_edge() {
            let port = self.inner.tunnels.local_port(env.id, self.edge_wait(&config)).await?;
            let addr = EngineAddr::Tcp { host: "127.0.0.1".into(), port };
            let engine = self.edge_engine(&addr)?;
            (addr, engine)
        } else {
            let addr = EngineAddr::parse(&agent_url(&env.url))?;
            let engine = self.agent_engine(env, &addr, &mut config).await?;
            (addr, engine)
        };
        let base: axum::http::Uri = format!("{}{}", addr.base(), crane_docker::agent::KUBERNETES_PREFIX).parse()?;
        let service = tower::ServiceBuilder::new()
            .layer(kube::client::middleware::BaseUriLayer::new(base))
            .service(tower::service_fn(move |req| engine.request(req)));
        Ok(kube::Client::new(service, "default"))
    }

    pub fn forget_engine(&self, id: i64) {
        self.inner.engines.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
        if let Ok(mut m) = self.inner.kube_clients.try_lock() {
            m.remove(&id);
        }
    }

    /// Kubernetes client for an environment (cached).
    pub async fn kube_client(&self, env: &Environment) -> anyhow::Result<kube::Client> {
        let mut map = self.inner.kube_clients.lock().await;
        if let Some(c) = map.get(&env.id) {
            return Ok(c.clone());
        }
        let client = if matches!(env.kind, EnvironmentKind::KubernetesAgent | EnvironmentKind::KubernetesEdgeAgent) {
            self.agent_kube_client(env).await?
        } else {
            crane_kube::cluster::client(self.kube_config(env).await?)?
        };
        map.insert(env.id, client.clone());
        Ok(client)
    }

    /// Connection settings of a Kubernetes environment (server URL, CA, credentials).
    pub async fn kube_config(&self, env: &Environment) -> anyhow::Result<kube::Config> {
        Ok(match env.kind {
            EnvironmentKind::KubernetesLocal => crane_kube::cluster::in_cluster_config()?,
            EnvironmentKind::KubernetesKubeconfig => {
                let cfg = self.store().environment_config(env.id).await?;
                let sid = cfg["kubeconfig_secret"].as_i64().context("environment has no kubeconfig")?;
                let yaml = String::from_utf8(self.secrets().decrypt(&self.store().secret(sid).await?)?)?;
                crane_kube::cluster::kubeconfig_config(&yaml).await?
            }
            EnvironmentKind::KubernetesAgent | EnvironmentKind::KubernetesEdgeAgent => {
                anyhow::bail!("Kubernetes agent environments have no direct API access (Helm needs one)")
            }
            _ => anyhow::bail!("not a Kubernetes environment reachable directly"),
        })
    }

    /// Marks a stack as having an operation in progress; false if it already had one.
    pub fn try_lock_stack(&self, id: i64) -> bool {
        self.inner.busy_stacks.lock().unwrap_or_else(|e| e.into_inner()).insert(id)
    }

    pub fn unlock_stack(&self, id: i64) {
        self.inner.busy_stacks.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
    }

    /// Outbound HTTP client (identity providers).
    /// Registers the HTTPS listener's configuration (main).
    pub fn set_https(&self, c: axum_server::tls_rustls::RustlsConfig) {
        *self.inner.https.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(c);
    }

    /// The HTTPS listener's configuration, when one runs.
    pub fn https(&self) -> Option<axum_server::tls_rustls::RustlsConfig> {
        self.inner.https.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    pub fn http(&self) -> &reqwest::Client {
        &self.inner.http
    }

    /// Decrypted credentials of every registry that has a password.
    pub async fn registry_auths(&self) -> anyhow::Result<Vec<crane_docker::registry::RegistryAuth>> {
        let mut out = Vec::new();
        for r in self.store().registries().await? {
            match self.registry_auth(&r).await {
                Ok(a) => out.extend(a),
                // One registry whose token exchange fails must not block the others.
                Err(e) => tracing::warn!(registry = r.id, error = %e, "registry credentials unavailable"),
            }
        }
        Ok(out)
    }

    pub async fn registry_auth(
        &self,
        r: &crane_store::RegistryRecord,
    ) -> anyhow::Result<Option<crane_docker::registry::RegistryAuth>> {
        let Some(sid) = r.password_secret else { return Ok(None) };
        let password = String::from_utf8(self.secrets().decrypt(&self.store().secret(sid).await?)?)?;
        if r.kind == crane_compat::registries::registry_type::ECR {
            // The stored pair is an access key: exchange it for a registry token.
            let creds = crate::sigv4::Credentials { access_key_id: r.username.clone(), secret_access_key: password };
            let t = crate::ecr::token(r.id, &r.url, &creds, self.config().ecr_endpoint.as_deref()).await?;
            return Ok(Some(crane_docker::registry::RegistryAuth {
                server: r.url.clone(),
                username: t.username,
                password: t.password,
            }));
        }
        Ok(Some(crane_docker::registry::RegistryAuth { server: r.url.clone(), username: r.username.clone(), password }))
    }

    /// Public key presented to agents (hex DER).
    pub fn agent_public_key(&self) -> String {
        self.inner.agent.public_key_hex()
    }

    pub fn instance_id(&self) -> &str {
        &self.inner.instance_id
    }

    pub fn uptime_secs(&self) -> u64 {
        self.inner.started.elapsed().as_secs()
    }

    /// Monotonic seconds since start (rate limiting).
    pub fn mono_secs(&self) -> f64 {
        self.inner.started.elapsed().as_secs_f64()
    }
}

/// Agent URL in the `tcp://host:port` form the engine client expects (accepts
/// `https://`, `tcp://` or a bare `host:port`, as stored by imports and the compatible
/// API).
pub fn agent_url(url: &str) -> String {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("tcp://")).unwrap_or(url);
    format!("tcp://{}", rest.trim_end_matches('/'))
}

/// Wall-clock seconds since the Unix epoch.
pub fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Builds the SSO providers enabled by the configuration.
fn providers(config: &Config) -> Vec<Provider> {
    let base = config.public_url.as_deref().unwrap_or("http://localhost:9000").trim_end_matches('/').to_owned();
    let mut out = Vec::new();
    let mut add =
        |kind: ProviderKind, id: &Option<String>, secret: &Option<String>, endpoints: Endpoints, hd: Option<String>| {
            if let (Some(id), Some(secret)) = (id, secret) {
                let endpoints = match &config.oauth_test_base {
                    Some(t) => Endpoints {
                        authorize: format!("{t}/authorize"),
                        token: format!("{t}/token"),
                        api_or_issuer: match kind {
                            ProviderKind::GitHub => t.clone(),
                            ProviderKind::Google | ProviderKind::Oidc => endpoints.api_or_issuer,
                        },
                    },
                    None => endpoints,
                };
                out.push(Provider {
                    kind,
                    client_id: id.clone(),
                    client_secret: secret.clone(),
                    redirect_uri: format!("{base}/api/auth/oauth/{}/callback", kind.id()),
                    endpoints,
                    hosted_domain: hd,
                    display_name: None,
                    scopes: None,
                });
            }
        };
    add(ProviderKind::GitHub, &config.github_client_id, &config.github_client_secret, Endpoints::github(), None);
    add(
        ProviderKind::Google,
        &config.google_client_id,
        &config.google_client_secret,
        Endpoints::google(),
        config.google_hosted_domain.clone(),
    );
    if let (Some(issuer), Some(id), Some(secret)) =
        (&config.oidc_issuer, &config.oidc_client_id, &config.oidc_client_secret)
    {
        let issuer = issuer.trim_end_matches('/').to_owned();
        if !issuer.starts_with("https://") && config.oauth_test_base.is_none() {
            tracing::warn!(%issuer, "the OpenID Connect issuer is not https: generic SSO disabled");
        } else {
            out.push(Provider {
                kind: ProviderKind::Oidc,
                client_id: id.clone(),
                client_secret: secret.clone(),
                redirect_uri: format!("{base}/api/auth/oauth/oidc/callback"),
                // Filled from the discovery document when used.
                endpoints: Endpoints { authorize: String::new(), token: String::new(), api_or_issuer: issuer },
                hosted_domain: None,
                display_name: Some(config.oidc_name.clone()),
                scopes: Some(config.oidc_scopes.clone()),
            });
        }
    }
    if !out.is_empty() && config.public_url.is_none() {
        tracing::warn!("SSO enabled without --public-url; redirect URIs use http://localhost:9000");
    }
    out
}

/// Reads the instance id from the settings, creating it on first start.
/// Key pair presented to agents: imported or generated once, stored encrypted.
async fn agent_signer(store: &Store, secrets: &SecretBox) -> anyhow::Result<AgentSigner> {
    if let Some(sid) = store.setting::<i64>(AGENT_KEY_SETTING).await? {
        let pem = String::from_utf8(secrets.decrypt(&store.secret(sid).await?)?)?;
        return Ok(AgentSigner::from_pem(&pem)?);
    }
    let signer = AgentSigner::generate()?;
    store_agent_key(store, secrets, &signer.to_pem()?).await?;
    Ok(signer)
}

pub(crate) const AGENT_KEY_SETTING: &str = "agent_key_secret";
const TUNNEL_KEY_SETTING: &str = "tunnel_host_key_secret";

/// Host key of the edge tunnel server: generated once, stored encrypted (its
/// fingerprint is part of every edge key, so it must not change).
async fn tunnel_host_key(store: &Store, secrets: &SecretBox) -> anyhow::Result<crate::tunnel::ssh::HostKey> {
    if let Some(sid) = store.setting::<i64>(TUNNEL_KEY_SETTING).await? {
        let seed: [u8; 32] = secrets
            .decrypt(&store.secret(sid).await?)?
            .try_into()
            .map_err(|_| anyhow::anyhow!("invalid tunnel host key"))?;
        return Ok(crate::tunnel::ssh::HostKey::from_seed(seed));
    }
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).map_err(|e| anyhow::anyhow!("no randomness: {e}"))?;
    let sid = store.put_secret("tunnel_host_key", &secrets.encrypt(&seed)?).await?;
    store.set_setting(TUNNEL_KEY_SETTING, &sid).await?;
    Ok(crate::tunnel::ssh::HostKey::from_seed(seed))
}

/// Stores (replacing any previous one) the agent private key PEM.
pub(crate) async fn store_agent_key(store: &Store, secrets: &SecretBox, pem: &str) -> anyhow::Result<()> {
    let old = store.setting::<i64>(AGENT_KEY_SETTING).await?;
    let sid = store.put_secret("agent_key", &secrets.encrypt(pem.as_bytes())?).await?;
    store.set_setting(AGENT_KEY_SETTING, &sid).await?;
    if let Some(old) = old {
        store.delete_secret(old).await?;
    }
    Ok(())
}

async fn instance_id(store: &Store) -> anyhow::Result<String> {
    if let Some(id) = store.setting::<String>("instance_id").await? {
        return Ok(id);
    }
    let id = uuid::Uuid::new_v4().to_string();
    store.set_setting("instance_id", &id).await?;
    Ok(id)
}

/// Loads the JWT signing key (stored encrypted), generating it on first start.
async fn jwt_key(store: &Store, secrets: &SecretBox) -> anyhow::Result<Vec<u8>> {
    let b64 = base64::engine::general_purpose::STANDARD;
    if let Some(enc) = store.setting::<String>("jwt_key").await? {
        let ct = b64.decode(enc).context("decoding jwt key")?;
        return secrets.decrypt(&ct).context("decrypting jwt key (wrong secret key file?)");
    }
    let key = crane_auth::jwt::generate_key();
    store.set_setting("jwt_key", &b64.encode(secrets.encrypt(&key)?)).await?;
    Ok(key)
}

/// Creates the `admin` user from `--admin-password-file` when no user exists.
async fn bootstrap_admin(config: &Config, store: &Store) -> anyhow::Result<()> {
    let Some(path) = &config.admin_password_file else { return Ok(()) };
    if !store.users().await?.is_empty() {
        return Ok(());
    }
    let pw = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let pw = pw.trim_end_matches(['\n', '\r']);
    let hash = crane_auth::password::hash(pw)?;
    store
        .create_user(NewUser { id: None, username: "admin".into(), password_hash: Some(hash), role: GlobalRole::Admin })
        .await?;
    tracing::info!("created initial administrator 'admin' from the admin password file");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn agent_urls_are_normalised() {
        assert_eq!(agent_url("10.0.0.1:9001"), "tcp://10.0.0.1:9001");
        assert_eq!(agent_url("tcp://agent:9001"), "tcp://agent:9001");
        assert_eq!(agent_url("https://agent:9001/"), "tcp://agent:9001");
    }

    #[tokio::test]
    async fn open_is_idempotent_and_keeps_ids_and_keys() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = Config::parse_from(["container-crane", "--data", dir.path().to_str().unwrap()]);
        let a = AppState::open(cfg.clone()).await.unwrap();
        let id = a.instance_id().to_owned();
        let user = crane_core::model::User { id: 1, username: "x".into(), role: GlobalRole::User, token_version: 0 };
        let token = a.jwt().issue(&user, now_unix()).unwrap();
        assert!(a.setup_token().is_some());
        drop(a);
        let b = AppState::open(cfg).await.unwrap();
        assert_eq!(b.instance_id(), id);
        assert!(b.jwt().verify(&token, now_unix()).is_ok(), "signing key must survive restarts");
    }

    #[tokio::test]
    async fn admin_password_file_bootstraps_admin() {
        let dir = tempfile::tempdir().unwrap();
        let pw = dir.path().join("pw");
        std::fs::write(&pw, "a-long-admin-password\n").unwrap();
        let cfg = Config::parse_from([
            "container-crane",
            "--data",
            dir.path().to_str().unwrap(),
            "--admin-password-file",
            pw.to_str().unwrap(),
        ]);
        let s = AppState::open(cfg).await.unwrap();
        assert!(s.setup_token().is_none());
        let admin = s.store().user_by_username("admin").await.unwrap();
        assert!(
            crane_auth::password::verify("a-long-admin-password", admin.password_hash.as_deref().unwrap()).is_some()
        );
    }
}
