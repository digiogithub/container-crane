//! Command-line flags and environment configuration.

use std::net::SocketAddr;
use std::path::PathBuf;

use clap::{Parser, ValueEnum};

/// Log output format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum LogFormat {
    Pretty,
    Json,
}

/// container-crane server configuration.
///
/// Flag names follow the reference product where that eases a swap (`--data`,
/// `--bind`, `--bind-https`, `--tunnel-port`, `--http-disabled`).
#[derive(Debug, Clone, Parser)]
#[command(name = "container-crane", version, about)]
pub struct Config {
    /// Data directory (database, stack files, certificates).
    #[arg(long, env = "CRANE_DATA", default_value = "/data")]
    pub data: PathBuf,

    /// Key file used to encrypt secrets at rest (32 raw bytes). Default:
    /// `<data>/secret.key`, created on first start.
    #[arg(long, env = "CRANE_SECRET_KEY_FILE")]
    pub secret_key_file: Option<PathBuf>,

    /// HTTP listen address.
    #[arg(long, env = "CRANE_BIND", default_value = "0.0.0.0:9000")]
    pub bind: SocketAddr,

    /// HTTPS listen address. Uses `--tls-cert`/`--tls-key`, or a self-signed
    /// certificate generated under `<data>/certs/` on first start.
    #[arg(long, env = "CRANE_BIND_HTTPS", default_value = "0.0.0.0:9443")]
    pub bind_https: SocketAddr,

    /// Disable the HTTPS listener (e.g. behind a TLS-terminating ingress).
    #[arg(long, env = "CRANE_HTTPS_DISABLED", default_value_t = false)]
    pub https_disabled: bool,

    /// PEM certificate chain for the HTTPS listener.
    #[arg(long, env = "CRANE_TLS_CERT", requires = "tls_key")]
    pub tls_cert: Option<PathBuf>,

    /// PEM private key for the HTTPS listener.
    #[arg(long, env = "CRANE_TLS_KEY", requires = "tls_cert")]
    pub tls_key: Option<PathBuf>,

    /// Disable the plain HTTP listener.
    #[arg(long, env = "CRANE_HTTP_DISABLED", default_value_t = false)]
    pub http_disabled: bool,

    /// Version string reported by the compatible API (`/api/status`,
    /// `/api/system/version`); some clients branch on it.
    #[arg(long, env = "CRANE_COMPAT_VERSION", default_value = "2.45.0")]
    pub compat_version: String,

    /// Session (JWT) lifetime, in seconds.
    #[arg(long, env = "CRANE_SESSION_TIMEOUT", default_value_t = 8 * 3600)]
    pub session_timeout: u64,

    /// Minimum password length for local users.
    #[arg(long, env = "CRANE_PASSWORD_MIN_LENGTH", default_value_t = 12)]
    pub password_min_length: usize,

    /// File holding the initial admin password (plain text). When set and no user exists,
    /// an `admin` user is created at start and no setup token is needed.
    #[arg(long, env = "CRANE_ADMIN_PASSWORD_FILE")]
    pub admin_password_file: Option<PathBuf>,

    /// Seconds after start during which the first administrator can be created.
    #[arg(long, env = "CRANE_SETUP_WINDOW", default_value_t = 300)]
    pub setup_window: u64,

    /// Reverse proxies whose `X-Forwarded-For` is believed (comma-separated addresses or
    /// CIDRs). Other peers are taken as the client, whatever the header says.
    #[arg(long, env = "CRANE_TRUSTED_PROXIES", value_delimiter = ',', default_value = "127.0.0.1/32,::1/128")]
    pub trusted_proxies: Vec<crate::client_ip::Cidr>,

    /// Do not require the setup token for the first administrator (trusted networks only).
    #[arg(long, env = "CRANE_NO_SETUP_TOKEN", default_value_t = false)]
    pub no_setup_token: bool,

    /// Public base URL of this server (e.g. `https://crane.example.com`), used to build
    /// OAuth redirect URIs: `<public-url>/api/auth/oauth/<provider>/callback`.
    #[arg(long, env = "CRANE_PUBLIC_URL")]
    pub public_url: Option<String>,

    /// GitHub OAuth app client id (enables GitHub SSO together with the secret).
    #[arg(long, env = "CRANE_GITHUB_CLIENT_ID")]
    pub github_client_id: Option<String>,

    /// GitHub OAuth app client secret.
    #[arg(long, env = "CRANE_GITHUB_CLIENT_SECRET", hide_env_values = true)]
    pub github_client_secret: Option<String>,

    /// Google OAuth client id (enables Google SSO together with the secret).
    #[arg(long, env = "CRANE_GOOGLE_CLIENT_ID")]
    pub google_client_id: Option<String>,

    /// Google OAuth client secret.
    #[arg(long, env = "CRANE_GOOGLE_CLIENT_SECRET", hide_env_values = true)]
    pub google_client_secret: Option<String>,

    /// Only accept Google Workspace accounts of this domain (`hd` claim).
    #[arg(long, env = "CRANE_GOOGLE_HOSTED_DOMAIN")]
    pub google_hosted_domain: Option<String>,

    /// Generic OpenID Connect provider: issuer URL (endpoints come from its discovery
    /// document); enabled together with the client id and secret.
    #[arg(long, env = "CRANE_OIDC_ISSUER")]
    pub oidc_issuer: Option<String>,

    /// Generic OpenID Connect client id.
    #[arg(long, env = "CRANE_OIDC_CLIENT_ID")]
    pub oidc_client_id: Option<String>,

    /// Generic OpenID Connect client secret.
    #[arg(long, env = "CRANE_OIDC_CLIENT_SECRET", hide_env_values = true)]
    pub oidc_client_secret: Option<String>,

    /// Name of the generic OpenID Connect provider on the login page.
    #[arg(long, env = "CRANE_OIDC_NAME", default_value = "Single sign-on")]
    pub oidc_name: String,

    /// Scopes requested from the generic OpenID Connect provider.
    #[arg(long, env = "CRANE_OIDC_SCOPES", default_value = "openid email profile")]
    pub oidc_scopes: String,

    /// Testing only: base URL replacing every provider endpoint.
    #[arg(long, hide = true)]
    pub oauth_test_base: Option<String>,

    /// Import a reference-product data directory (holding `portainer.db` or
    /// `portainer.edb`, `compose/`, `tls/`) on first start. Refused when our database
    /// already has users that did not come from this import; skipped once imported.
    #[arg(long, env = "CRANE_IMPORT_PORTAINER", conflicts_with = "import_from_url")]
    pub import_portainer: Option<PathBuf>,

    /// Import from a running instance through its compatible API on first start
    /// (when its data directory is not reachable). Lossy: passwords, API keys, TLS
    /// files and registry passwords are not served by that API. Needs
    /// `--import-api-key-file` (an administrator's key) and `--admin-password-file`,
    /// which becomes the password of that administrator here.
    #[arg(long, env = "CRANE_IMPORT_FROM_URL", requires_all = ["import_api_key_file", "admin_password_file"])]
    pub import_from_url: Option<String>,

    /// File holding the source administrator's API key for `--import-from-url`.
    #[arg(long, env = "CRANE_IMPORT_API_KEY_FILE")]
    pub import_api_key_file: Option<PathBuf>,

    /// Accept the source's TLS certificate without verification (self-signed 9443).
    #[arg(long, env = "CRANE_IMPORT_TLS_SKIP_VERIFY")]
    pub import_tls_skip_verify: bool,

    /// Key file of an encrypted source database (`/run/secrets/portainer` upstream).
    #[arg(long, env = "CRANE_IMPORT_KEY_FILE")]
    pub import_key_file: Option<PathBuf>,

    /// Shared secret configured on the agents (`AGENT_SECRET`); without it agents pin
    /// the first server key they see.
    #[arg(long, env = "AGENT_SECRET", hide_env_values = true)]
    pub agent_secret: Option<String>,

    /// Docker Hub token and registry address instead of `https://auth.docker.io` and
    /// `https://registry-1.docker.io` (tests; one server answering both).
    #[arg(long, env = "CRANE_DOCKERHUB_ENDPOINT", hide = true)]
    pub dockerhub_endpoint: Option<String>,

    /// ECR API address instead of `https://api.ecr.<region>.amazonaws.com` (tests).
    #[arg(long, env = "CRANE_ECR_ENDPOINT", hide = true)]
    pub ecr_endpoint: Option<String>,

    /// Edge tunnel listener (edge agents open their reverse tunnel here).
    #[arg(long, env = "CRANE_TUNNEL_ADDR", default_value = "0.0.0.0:8000")]
    pub tunnel_addr: SocketAddr,

    /// Port of the edge tunnel listener, overriding the port of `--tunnel-addr` (the
    /// reference product's flag name).
    #[arg(long, env = "CRANE_TUNNEL_PORT")]
    pub tunnel_port: Option<u16>,

    /// Do not start the edge tunnel listener (edge agents then poll but cannot be
    /// reached).
    #[arg(long, env = "CRANE_TUNNEL_DISABLED", default_value_t = false)]
    pub tunnel_disabled: bool,

    /// Seconds between edge agent polls (told to the agents in every poll answer).
    #[arg(long, env = "CRANE_EDGE_CHECKIN_INTERVAL", default_value_t = 5)]
    pub edge_checkin_interval: u64,

    /// Seconds between Docker snapshots of async edge agents (told to them in every
    /// answer; they ping and fetch commands every check-in interval).
    #[arg(long, env = "CRANE_EDGE_ASYNC_SNAPSHOT_INTERVAL", default_value_t = 60)]
    pub edge_async_snapshot_interval: u64,

    /// Seconds without traffic after which an edge tunnel is closed.
    #[arg(long, env = "CRANE_EDGE_TUNNEL_IDLE", default_value_t = 300)]
    pub edge_tunnel_idle: u64,

    /// Seconds a tunnel connection may take from TCP accept to an open tunnel
    /// (HTTP upgrade, SSH handshake, authentication and configuration).
    #[arg(long, env = "CRANE_TUNNEL_HANDSHAKE_TIMEOUT", default_value_t = 30, hide = true)]
    pub tunnel_handshake_timeout: u64,

    /// Most simultaneous connections to the tunnel listener.
    #[arg(long, env = "CRANE_TUNNEL_MAX_CONNECTIONS", default_value_t = 256, hide = true)]
    pub tunnel_max_connections: usize,

    /// Most simultaneous connections to the tunnel listener from one address.
    #[arg(long, env = "CRANE_TUNNEL_MAX_PER_IP", default_value_t = 8, hide = true)]
    pub tunnel_max_per_ip: usize,

    /// Seconds between environment snapshots (0 disables the job).
    #[arg(long, env = "CRANE_SNAPSHOT_INTERVAL", default_value_t = 300)]
    pub snapshot_interval: u64,

    /// `docker` CLI used for compose stacks (needs the compose plugin).
    #[arg(long, env = "CRANE_DOCKER_BIN", default_value = "docker")]
    pub docker_bin: PathBuf,

    /// Image of the web kubectl shell pod (needs `sh`, `sleep` and `kubectl`; runs as
    /// a non-root user with a read-only root filesystem).
    #[arg(long, env = "CRANE_KUBECTL_SHELL_IMAGE", default_value = "docker.io/alpine/kubectl:1.37.4")]
    pub kubectl_shell_image: String,

    /// Namespace, in each Kubernetes environment, for kubectl shell pods and the
    /// per-user ServiceAccounts (created when missing).
    #[arg(long, env = "CRANE_KUBECTL_SHELL_NAMESPACE", default_value = "crane-shell")]
    pub kubectl_shell_namespace: String,

    /// URL of an app templates document (`{"version": "3", "templates": [...]}`);
    /// empty: no app templates. Administrators can change it (`TemplatesURL`).
    #[arg(long = "templates", env = "CRANE_TEMPLATES_URL", default_value = "")]
    pub templates_url: String,

    /// Global Helm chart repository offered to every user (empty: none). Administrators
    /// can change it (`HelmRepositoryURL`).
    #[arg(long = "helm-repository", env = "CRANE_HELM_REPOSITORY", default_value = "")]
    pub helm_repository: String,

    /// `helm` binary (v3 or v4) used for charts and releases.
    #[arg(long, env = "CRANE_HELM_BIN", default_value = "helm")]
    pub helm_bin: String,

    /// Timeout of one compose operation, in seconds.
    #[arg(long, env = "CRANE_COMPOSE_TIMEOUT", default_value_t = 900)]
    pub compose_timeout: u64,

    /// Log format.
    #[arg(long, env = "CRANE_LOG_FORMAT", value_enum, default_value = "pretty")]
    pub log_format: LogFormat,

    /// Log filter (tracing `EnvFilter` syntax).
    #[arg(long, env = "CRANE_LOG", default_value = "info")]
    pub log_level: String,
}

impl Config {
    /// Effective edge tunnel listen address.
    pub fn tunnel_listen(&self) -> SocketAddr {
        let mut a = self.tunnel_addr;
        if let Some(p) = self.tunnel_port {
            a.set_port(p);
        }
        a
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_reference_ports() {
        let c = Config::parse_from(["container-crane"]);
        assert_eq!(c.bind.port(), 9000);
        assert_eq!(c.bind_https.port(), 9443);
        assert_eq!(c.data, PathBuf::from("/data"));
        assert_eq!(c.tunnel_listen().to_string(), "0.0.0.0:8000");
        let c = Config::parse_from(["container-crane", "--tunnel-port", "8100"]);
        assert_eq!(c.tunnel_listen().port(), 8100);
    }

    #[test]
    fn flags_override_defaults() {
        let c = Config::parse_from(["container-crane", "--data", "/tmp/x", "--bind", "127.0.0.1:8080"]);
        assert_eq!(c.data, PathBuf::from("/tmp/x"));
        assert_eq!(c.bind.to_string(), "127.0.0.1:8080");
    }
}
