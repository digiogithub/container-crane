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

    /// HTTPS listen address (TODO: TLS listener, CRANE-US-0001 follow-up).
    #[arg(long, env = "CRANE_BIND_HTTPS", default_value = "0.0.0.0:9443")]
    pub bind_https: SocketAddr,

    /// Disable the plain HTTP listener.
    #[arg(long, env = "CRANE_HTTP_DISABLED", default_value_t = false)]
    pub http_disabled: bool,

    /// Version string reported by the compatible API (`/api/status`,
    /// `/api/system/version`); some clients branch on it.
    #[arg(long, env = "CRANE_COMPAT_VERSION", default_value = "2.45.0")]
    pub compat_version: String,

    /// Log format.
    #[arg(long, env = "CRANE_LOG_FORMAT", value_enum, default_value = "pretty")]
    pub log_format: LogFormat,

    /// Log filter (tracing `EnvFilter` syntax).
    #[arg(long, env = "CRANE_LOG", default_value = "info")]
    pub log_level: String,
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
    }

    #[test]
    fn flags_override_defaults() {
        let c = Config::parse_from(["container-crane", "--data", "/tmp/x", "--bind", "127.0.0.1:8080"]);
        assert_eq!(c.data, PathBuf::from("/tmp/x"));
        assert_eq!(c.bind.to_string(), "127.0.0.1:8080");
    }
}
