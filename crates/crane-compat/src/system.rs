//! `/api/status` and `/api/system/*` payloads.

use serde::{Deserialize, Serialize};

/// Response of `GET /api/status` (public, unauthenticated).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Status {
    /// The compatibility version clients see (configurable, see ADR 0008).
    pub version: String,
    #[serde(rename = "InstanceID")]
    pub instance_id: String,
}

/// Build information nested in [`SystemVersion`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "PascalCase")]
pub struct BuildInfo {
    pub build_number: String,
    pub image_tag: String,
    pub nodejs_version: String,
    pub yarn_version: String,
    pub webpack_version: String,
    pub go_version: String,
    pub git_commit: String,
}

/// Response of `GET /api/system/version`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct SystemVersion {
    pub latest_version: String,
    pub update_available: bool,
    pub server_version: String,
    #[serde(rename = "DatabaseVersion")]
    pub database_version: String,
    pub server_edition: String,
    pub build: BuildInfo,
}

/// Response of `GET /api/system/info`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct SystemInfo {
    /// `Docker Standalone`, `Kubernetes` or `Unknown`.
    pub platform: String,
    pub edge_agents: i64,
    pub agents: i64,
}

/// Response of `GET /api/settings/public` (unauthenticated; the subset clients read).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct PublicSettings {
    /// 1 internal, 2 LDAP, 3 OAuth.
    pub authentication_method: i64,
    #[serde(rename = "OAuthLoginURI")]
    pub oauth_login_uri: String,
    #[serde(rename = "OAuthLogoutURI")]
    pub oauth_logout_uri: String,
    pub oauth_hide_internal_auth: bool,
    pub required_password_length: i64,
    pub enable_telemetry: bool,
    #[serde(rename = "LogoURL")]
    pub logo_url: String,
    pub enable_edge_compute_features: bool,
    pub show_kompose_build_option: bool,
    pub is_docker_desktop_extension: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn status_uses_compatible_field_names() {
        let s = Status { version: "2.45.0".into(), instance_id: "abc".into() };
        assert_eq!(serde_json::to_value(&s).unwrap(), json!({"Version": "2.45.0", "InstanceID": "abc"}));
    }

    #[test]
    fn system_version_round_trips() {
        let v = SystemVersion {
            latest_version: String::new(),
            update_available: false,
            server_version: "2.45.0".into(),
            database_version: "2.45.0".into(),
            server_edition: "CE".into(),
            build: BuildInfo::default(),
        };
        let j = serde_json::to_value(&v).unwrap();
        assert_eq!(j["ServerVersion"], "2.45.0");
        assert_eq!(j["Build"]["GitCommit"], "");
        let back: SystemVersion = serde_json::from_value(j).unwrap();
        assert_eq!(back, v);
    }
}
