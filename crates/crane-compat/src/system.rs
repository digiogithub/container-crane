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

/// `InternalAuthSettings` of [`Settings`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct InternalAuthSettings {
    pub required_password_length: i64,
}

/// Response of `GET /api/settings` (administrators): the subset this server implements.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Settings {
    /// 1 internal, 2 LDAP (OAuth/OIDC SSO is configured on our own endpoints, ADR 0006).
    pub authentication_method: i64,
    /// LDAP settings; the reader password is never returned.
    #[serde(rename = "LDAPSettings")]
    pub ldap_settings: LdapSettings,
    #[serde(rename = "LogoURL")]
    pub logo_url: String,
    /// Go duration, e.g. `5m`.
    pub snapshot_interval: String,
    /// Go duration, e.g. `8h`.
    pub user_session_timeout: String,
    pub kubeconfig_expiry: String,
    pub enable_telemetry: bool,
    #[serde(rename = "TemplatesURL")]
    pub templates_url: String,
    #[serde(rename = "HelmRepositoryURL")]
    pub helm_repository_url: String,
    pub enable_edge_compute_features: bool,
    /// container-crane: `/mcp` endpoint for agents (ADR 0014).
    #[serde(rename = "McpEnabled")]
    pub mcp_enabled: bool,
    /// container-crane: upper bound for the MCP management tools; users still need a
    /// grant (user, team or account role) and RBAC permission.
    #[serde(rename = "McpWriteTools")]
    pub mcp_write_tools: bool,
    pub black_listed_labels: Vec<serde_json::Value>,
    pub internal_auth_settings: InternalAuthSettings,
}

/// `PUT /api/settings` payload (keys are matched case-insensitively). Fields this
/// server does not implement are ignored; see `docs/api-coverage.md`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct SettingsUpdate {
    #[serde(default)]
    pub logourl: Option<String>,
    #[serde(default)]
    pub snapshotinterval: Option<String>,
    #[serde(default)]
    pub usersessiontimeout: Option<String>,
    #[serde(default)]
    pub enabletelemetry: Option<bool>,
    #[serde(default)]
    pub templatesurl: Option<String>,
    #[serde(default)]
    pub helmrepositoryurl: Option<String>,
    #[serde(default)]
    pub mcpenabled: Option<bool>,
    #[serde(default)]
    pub mcpwritetools: Option<bool>,
    /// 1 internal or 2 LDAP.
    #[serde(default)]
    pub authenticationmethod: Option<i64>,
    #[serde(default)]
    pub ldapsettings: Option<LdapSettingsUpdate>,
}

/// `LDAPSettings` of [`Settings`] (and of `POST /api/ldap/check`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct LdapSettings {
    pub anonymous_mode: bool,
    #[serde(rename = "ReaderDN")]
    pub reader_dn: String,
    /// First server URL (older clients read a single URL).
    #[serde(rename = "URL")]
    pub url: String,
    /// Server URLs, `ldap://host:port` or `ldaps://host:port`, tried in order.
    #[serde(rename = "URLs")]
    pub urls: Vec<String>,
    #[serde(rename = "TLSConfig")]
    pub tls_config: LdapTlsConfig,
    #[serde(rename = "StartTLS")]
    pub start_tls: bool,
    pub search_settings: Vec<LdapSearchSettings>,
    pub group_search_settings: Vec<LdapGroupSearchSettings>,
    pub auto_create_users: bool,
    /// 0 custom (the only kind this server distinguishes).
    pub server_type: i64,
    /// container-crane: a reader password is stored (it is never returned).
    pub password_set: bool,
}

/// `TLSConfig` of [`LdapSettings`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LdapTlsConfig {
    /// `ldaps://` (URLs without a scheme use it when true).
    #[serde(rename = "TLS")]
    pub tls: bool,
    #[serde(rename = "TLSSkipVerify")]
    pub tls_skip_verify: bool,
    /// container-crane: extra trusted CA certificate(s), PEM text (the reference API
    /// takes an uploaded file path instead).
    #[serde(rename = "TLSCACert")]
    pub tls_ca_cert: String,
}

/// One entry of `SearchSettings`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LdapSearchSettings {
    #[serde(rename = "BaseDN")]
    pub base_dn: String,
    #[serde(rename = "Filter")]
    pub filter: String,
    #[serde(rename = "UserNameAttribute")]
    pub username_attribute: String,
}

/// One entry of `GroupSearchSettings`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LdapGroupSearchSettings {
    #[serde(rename = "GroupBaseDN")]
    pub group_base_dn: String,
    #[serde(rename = "GroupFilter")]
    pub group_filter: String,
    #[serde(rename = "GroupAttribute")]
    pub group_attribute: String,
}

/// `LDAPSettings` in `PUT /api/settings` and `POST /api/ldap/check` (lowercase keys,
/// matched case-insensitively). Absent fields keep their stored value; an absent or
/// empty `Password` keeps the stored one.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct LdapSettingsUpdate {
    #[serde(default)]
    pub anonymousmode: Option<bool>,
    #[serde(default)]
    pub readerdn: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub urls: Option<Vec<String>>,
    #[serde(default)]
    pub tlsconfig: Option<LdapTlsUpdate>,
    #[serde(default)]
    pub starttls: Option<bool>,
    #[serde(default)]
    pub searchsettings: Option<Vec<LdapSearchUpdate>>,
    #[serde(default)]
    pub groupsearchsettings: Option<Vec<LdapGroupSearchUpdate>>,
    #[serde(default)]
    pub autocreateusers: Option<bool>,
}

/// `TLSConfig` of [`LdapSettingsUpdate`].
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct LdapTlsUpdate {
    #[serde(default)]
    pub tls: Option<bool>,
    #[serde(default)]
    pub tlsskipverify: Option<bool>,
    #[serde(default)]
    pub tlscacert: Option<String>,
}

/// One `SearchSettings` entry of [`LdapSettingsUpdate`].
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct LdapSearchUpdate {
    #[serde(default)]
    pub basedn: String,
    #[serde(default)]
    pub filter: String,
    #[serde(default)]
    pub usernameattribute: String,
}

/// One `GroupSearchSettings` entry of [`LdapSettingsUpdate`].
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct LdapGroupSearchUpdate {
    #[serde(default)]
    pub groupbasedn: String,
    #[serde(default)]
    pub groupfilter: String,
    #[serde(default)]
    pub groupattribute: String,
}

/// `POST /api/ldap/check` payload.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct LdapCheckPayload {
    #[serde(default)]
    pub ldapsettings: LdapSettingsUpdate,
}

/// Parses a Go duration made of `h`, `m` and `s` parts (`8h`, `1h30m`, `90s`).
pub fn parse_go_duration(s: &str) -> Option<u64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let (mut total, mut num) = (0u64, String::new());
    for c in s.chars() {
        if c.is_ascii_digit() {
            num.push(c);
            continue;
        }
        let n: u64 = num.parse().ok()?;
        num.clear();
        let mult = match c {
            'h' => 3600,
            'm' => 60,
            's' => 1,
            _ => return None,
        };
        total = total.checked_add(n.checked_mul(mult)?)?;
    }
    if !num.is_empty() {
        return None;
    }
    Some(total)
}

/// Formats seconds as a Go duration (`5m0s` style kept short: `5m`, `8h`, `1h30m`).
pub fn format_go_duration(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs % 3600 / 60, secs % 60);
    let mut out = String::new();
    if h > 0 {
        out.push_str(&format!("{h}h"));
    }
    if m > 0 {
        out.push_str(&format!("{m}m"));
    }
    if s > 0 || out.is_empty() {
        out.push_str(&format!("{s}s"));
    }
    out
}

#[cfg(test)]
mod settings_tests {
    use super::*;

    #[test]
    fn go_durations() {
        assert_eq!(parse_go_duration("8h"), Some(28800));
        assert_eq!(parse_go_duration("1h30m"), Some(5400));
        assert_eq!(parse_go_duration("90s"), Some(90));
        assert_eq!(parse_go_duration("5"), None);
        assert_eq!(parse_go_duration("5d"), None);
        assert_eq!(parse_go_duration(""), None);
        assert_eq!(format_go_duration(5400), "1h30m");
        assert_eq!(format_go_duration(300), "5m");
        assert_eq!(format_go_duration(0), "0s");
    }
}
