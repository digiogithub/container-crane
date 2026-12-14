//! LDAP authentication (ADR 0006): search the user with a reader account, then bind as
//! the entry found with the password the user typed. Optional group search returns the
//! names (`cn`) of the user's groups so the server can map them to teams.
//!
//! Every value that ends up in a filter is escaped as RFC 4515 requires, and empty
//! passwords are refused before any bind (an empty simple bind is an anonymous bind
//! that most servers accept).

use std::sync::Arc;
use std::time::Duration;

use ldap3::{LdapConnAsync, LdapConnSettings, Scope, SearchEntry};
use rustls::ClientConfig;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};

/// LDAP result code `invalidCredentials`.
const INVALID_CREDENTIALS: u32 = 49;

/// Errors of the LDAP client.
#[derive(Debug, thiserror::Error)]
pub enum LdapError {
    #[error("invalid LDAP settings: {0}")]
    Config(String),
    #[error("cannot reach the LDAP server: {0}")]
    Connect(String),
    #[error("the reader account was rejected by the LDAP server")]
    ReaderBind,
    #[error("an empty password is not accepted")]
    EmptyPassword,
    #[error("no LDAP entry matches the username")]
    UserNotFound,
    #[error("more than one LDAP entry matches the username")]
    Ambiguous,
    #[error("invalid credentials")]
    InvalidCredentials,
    #[error("LDAP operation failed: {0}")]
    Protocol(String),
}

impl From<ldap3::LdapError> for LdapError {
    fn from(e: ldap3::LdapError) -> Self {
        LdapError::Protocol(e.to_string())
    }
}

/// Where and how to look users up (`SearchSettings` in the compatible API).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UserSearch {
    pub base_dn: String,
    /// Extra filter ANDed with the username match, e.g. `(objectClass=inetOrgPerson)`.
    pub filter: String,
    /// Attribute holding the login name, e.g. `uid` or `sAMAccountName`.
    pub username_attribute: String,
}

/// Where and how to look up the user's groups (`GroupSearchSettings`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GroupSearch {
    pub base_dn: String,
    /// Extra filter ANDed with the membership match, e.g. `(objectClass=groupOfNames)`.
    pub filter: String,
    /// Membership attribute: `member` / `uniqueMember` hold the user DN; `memberUid`
    /// (posixGroup) holds the username.
    pub attribute: String,
}

/// Connection and search settings.
#[derive(Debug, Clone, Default)]
pub struct LdapConfig {
    /// `ldap://host:port` or `ldaps://host:port`; tried in order until one answers.
    pub urls: Vec<String>,
    pub start_tls: bool,
    /// Skip certificate verification (dangerous; off by default).
    pub tls_skip_verify: bool,
    /// Extra trusted CA certificates (PEM), added to the system roots.
    pub ca_pem: Option<String>,
    /// Search without binding (no reader account).
    pub anonymous_mode: bool,
    pub reader_dn: String,
    pub reader_password: String,
    pub user_search: Vec<UserSearch>,
    pub group_search: Vec<GroupSearch>,
    pub timeout: Duration,
}

/// A user the directory authenticated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LdapUser {
    pub dn: String,
    /// The username as the directory spells it (value of the username attribute).
    pub username: String,
    /// Names (`cn`) of the user's groups; empty without group search.
    pub groups: Vec<String>,
}

/// Escapes a value for use inside an LDAP filter (RFC 4515 section 3): `*`, `(`, `)`,
/// `\`, NUL and every byte outside printable ASCII become `\XX`.
pub fn escape_filter_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        match b {
            b'*' | b'(' | b')' | b'\\' | 0 => out.push_str(&format!("\\{b:02x}")),
            0x20..=0x7e => out.push(b as char),
            _ => out.push_str(&format!("\\{b:02x}")),
        }
    }
    out
}

/// Wraps a configured filter in parentheses when the administrator left them out.
fn normalize_filter(filter: &str) -> String {
    let f = filter.trim();
    if f.is_empty() || f.starts_with('(') { f.to_owned() } else { format!("({f})") }
}

/// Whether an attribute description is safe to splice into a filter (RFC 4512
/// `attributedescription`: a name or OID, options after `;`).
fn valid_attribute(attr: &str) -> bool {
    !attr.is_empty()
        && attr.len() <= 128
        && attr.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.' || c == ';')
}

/// The filter that finds `username`: `(&<filter>(<attribute>=<escaped username>))`.
pub fn user_filter(search: &UserSearch, username: &str) -> String {
    format!(
        "(&{}({}={}))",
        normalize_filter(&search.filter),
        search.username_attribute.trim(),
        escape_filter_value(username)
    )
}

/// The filter that finds the groups of a user: matches the user DN, or the username
/// for `memberUid` (posixGroup).
pub fn group_filter(search: &GroupSearch, user_dn: &str, username: &str) -> String {
    let attr = search.attribute.trim();
    let value = if attr.eq_ignore_ascii_case("memberuid") { username } else { user_dn };
    format!("(&{}({}={}))", normalize_filter(&search.filter), attr, escape_filter_value(value))
}

impl LdapConfig {
    /// Checks the settings before any network access.
    pub fn validate(&self) -> Result<(), LdapError> {
        if self.urls.is_empty() {
            return Err(LdapError::Config("at least one server URL is required".into()));
        }
        for u in &self.urls {
            let url = url::Url::parse(u).map_err(|e| LdapError::Config(format!("{u}: {e}")))?;
            if !matches!(url.scheme(), "ldap" | "ldaps") || url.host_str().is_none_or(str::is_empty) {
                return Err(LdapError::Config(format!("{u}: use ldap://host:port or ldaps://host:port")));
            }
            if url.scheme() == "ldaps" && self.start_tls {
                return Err(LdapError::Config("StartTLS applies to ldap:// URLs, not ldaps://".into()));
            }
        }
        if !self.anonymous_mode && self.reader_dn.trim().is_empty() {
            return Err(LdapError::Config("a reader DN is required (or anonymous mode)".into()));
        }
        for s in &self.user_search {
            if s.base_dn.trim().is_empty() || !valid_attribute(s.username_attribute.trim()) {
                return Err(LdapError::Config("user search needs a base DN and a username attribute".into()));
            }
        }
        for g in &self.group_search {
            if g.base_dn.trim().is_empty() || !valid_attribute(g.attribute.trim()) {
                return Err(LdapError::Config("group search needs a base DN and a membership attribute".into()));
            }
        }
        Ok(())
    }

    fn timeout(&self) -> Duration {
        if self.timeout.is_zero() { Duration::from_secs(10) } else { self.timeout }
    }

    fn tls_config(&self) -> Result<Arc<ClientConfig>, LdapError> {
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let builder = ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .map_err(|e| LdapError::Config(e.to_string()))?;
        if self.tls_skip_verify {
            return Ok(Arc::new(
                builder
                    .dangerous()
                    .with_custom_certificate_verifier(Arc::new(NoVerify(provider)))
                    .with_no_client_auth(),
            ));
        }
        let mut roots = rustls::RootCertStore::empty();
        for cert in rustls_native_certs::load_native_certs().certs {
            let _ = roots.add(cert);
        }
        if let Some(pem) = self.ca_pem.as_deref().filter(|p| !p.trim().is_empty()) {
            use rustls_pki_types::pem::PemObject;
            let mut added = 0;
            for cert in CertificateDer::pem_slice_iter(pem.as_bytes()) {
                let cert = cert.map_err(|e| LdapError::Config(format!("CA certificate: {e}")))?;
                roots.add(cert).map_err(|e| LdapError::Config(format!("CA certificate: {e}")))?;
                added += 1;
            }
            if added == 0 {
                return Err(LdapError::Config("CA certificate: no PEM certificate found".into()));
            }
        }
        Ok(Arc::new(builder.with_root_certificates(roots).with_no_client_auth()))
    }

    /// Opens a connection to the first server that answers.
    async fn connect(&self) -> Result<ldap3::Ldap, LdapError> {
        self.validate()?;
        let tls = self.tls_config()?;
        let mut last = String::new();
        for url in &self.urls {
            let settings = LdapConnSettings::new()
                .set_conn_timeout(self.timeout())
                .set_starttls(self.start_tls)
                .set_no_tls_verify(self.tls_skip_verify)
                .set_config(tls.clone());
            match LdapConnAsync::with_settings(settings, url).await {
                Ok((conn, mut ldap)) => {
                    tokio::spawn(async move {
                        if let Err(e) = conn.drive().await {
                            tracing::debug!(error = %e, "LDAP connection closed");
                        }
                    });
                    ldap.with_timeout(self.timeout());
                    return Ok(ldap);
                }
                Err(e) => {
                    tracing::warn!(url = %url, error = %e, "LDAP server unreachable");
                    last = format!("{url}: {e}");
                }
            }
        }
        Err(LdapError::Connect(last))
    }

    /// Connects and binds with the reader account (or not at all in anonymous mode).
    async fn reader(&self) -> Result<ldap3::Ldap, LdapError> {
        let mut ldap = self.connect().await?;
        if !self.anonymous_mode {
            if self.reader_password.is_empty() {
                return Err(LdapError::ReaderBind);
            }
            let res = ldap.simple_bind(&self.reader_dn, &self.reader_password).await?;
            if res.rc != 0 {
                let _ = ldap.unbind().await;
                return Err(if res.rc == INVALID_CREDENTIALS {
                    LdapError::ReaderBind
                } else {
                    LdapError::Protocol(res.to_string())
                });
            }
        }
        Ok(ldap)
    }
}

/// Binds with the reader account: the "test connection" check.
pub async fn test_connection(cfg: &LdapConfig) -> Result<(), LdapError> {
    let mut ldap = cfg.reader().await?;
    let _ = ldap.unbind().await;
    Ok(())
}

/// Authenticates `username` / `password` against the directory and returns the entry
/// and its groups. The password is checked by binding as the entry found.
pub async fn authenticate(cfg: &LdapConfig, username: &str, password: &str) -> Result<LdapUser, LdapError> {
    if password.is_empty() {
        return Err(LdapError::EmptyPassword);
    }
    if username.trim().is_empty() {
        return Err(LdapError::UserNotFound);
    }
    if cfg.user_search.is_empty() {
        return Err(LdapError::Config("no user search is configured".into()));
    }
    let mut ldap = cfg.reader().await?;
    let result = async {
        let (dn, canonical) = find_user(&mut ldap, cfg, username).await?;
        let groups = find_groups(&mut ldap, cfg, &dn, &canonical).await?;
        // Bind last: the same connection then carries the user's identity, which is fine
        // because nothing else is done on it.
        let res = ldap.simple_bind(&dn, password).await?;
        match res.rc {
            0 => Ok(LdapUser { dn, username: canonical, groups }),
            INVALID_CREDENTIALS => Err(LdapError::InvalidCredentials),
            _ => Err(LdapError::Protocol(res.to_string())),
        }
    }
    .await;
    let _ = ldap.unbind().await;
    result
}

async fn find_user(ldap: &mut ldap3::Ldap, cfg: &LdapConfig, username: &str) -> Result<(String, String), LdapError> {
    let mut found: Vec<(String, String)> = Vec::new();
    for s in &cfg.user_search {
        let filter = user_filter(s, username);
        let attr = s.username_attribute.trim();
        let (entries, _) = ldap.search(s.base_dn.trim(), Scope::Subtree, &filter, vec![attr]).await?.success()?;
        for e in entries {
            let e = SearchEntry::construct(e);
            let canonical = e
                .attrs
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(attr))
                .and_then(|(_, v)| v.first().cloned())
                .unwrap_or_else(|| username.to_owned());
            if !found.iter().any(|(dn, _)| dn.eq_ignore_ascii_case(&e.dn)) {
                found.push((e.dn, canonical));
            }
        }
    }
    match found.len() {
        0 => Err(LdapError::UserNotFound),
        1 => found.pop().ok_or(LdapError::UserNotFound),
        _ => Err(LdapError::Ambiguous),
    }
}

async fn find_groups(
    ldap: &mut ldap3::Ldap,
    cfg: &LdapConfig,
    dn: &str,
    username: &str,
) -> Result<Vec<String>, LdapError> {
    let mut groups: Vec<String> = Vec::new();
    for g in &cfg.group_search {
        let filter = group_filter(g, dn, username);
        let (entries, _) = ldap.search(g.base_dn.trim(), Scope::Subtree, &filter, vec!["cn"]).await?.success()?;
        for e in entries {
            let e = SearchEntry::construct(e);
            for (k, values) in e.attrs {
                if k.eq_ignore_ascii_case("cn") {
                    for v in values {
                        if !groups.iter().any(|x| x.eq_ignore_ascii_case(&v)) {
                            groups.push(v);
                        }
                    }
                }
            }
        }
    }
    Ok(groups)
}

/// Accepts any server certificate (only when the administrator turned verification off).
#[derive(Debug)]
struct NoVerify(Arc<CryptoProvider>);

impl ServerCertVerifier for NoVerify {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_rfc4515_specials() {
        assert_eq!(escape_filter_value("alice"), "alice");
        assert_eq!(escape_filter_value("*"), "\\2a");
        assert_eq!(escape_filter_value("a(b)c"), "a\\28b\\29c");
        assert_eq!(escape_filter_value("back\\slash"), "back\\5cslash");
        assert_eq!(escape_filter_value("nul\0"), "nul\\00");
        assert_eq!(escape_filter_value("é"), "\\c3\\a9");
        assert_eq!(escape_filter_value("tab\t"), "tab\\09");
    }

    #[test]
    fn injection_attempts_stay_literal() {
        let s = UserSearch {
            base_dn: "dc=example,dc=org".into(),
            filter: "(objectClass=inetOrgPerson)".into(),
            username_attribute: "uid".into(),
        };
        assert_eq!(user_filter(&s, "alice"), "(&(objectClass=inetOrgPerson)(uid=alice))");
        assert_eq!(user_filter(&s, "*"), "(&(objectClass=inetOrgPerson)(uid=\\2a))");
        assert_eq!(user_filter(&s, "alice)(|(uid=*"), "(&(objectClass=inetOrgPerson)(uid=alice\\29\\28|\\28uid=\\2a))");
        // The escaped filter still parses as one equality match.
        assert_eq!(user_filter(&s, "x)(uid=*))(|(uid=*").matches('(').count(), 3);
    }

    #[test]
    fn filters_without_parentheses_or_empty() {
        let s =
            UserSearch { base_dn: "o=x".into(), filter: "objectClass=person".into(), username_attribute: "uid".into() };
        assert_eq!(user_filter(&s, "bob"), "(&(objectClass=person)(uid=bob))");
        let s = UserSearch { filter: "  ".into(), ..s };
        assert_eq!(user_filter(&s, "bob"), "(&(uid=bob))");
    }

    #[test]
    fn group_filters_use_dn_or_username() {
        let g = GroupSearch {
            base_dn: "ou=groups,dc=example,dc=org".into(),
            filter: "(objectClass=groupOfNames)".into(),
            attribute: "member".into(),
        };
        assert_eq!(
            group_filter(&g, "uid=a*,ou=people,dc=example,dc=org", "a*"),
            "(&(objectClass=groupOfNames)(member=uid=a\\2a,ou=people,dc=example,dc=org))"
        );
        let g = GroupSearch { attribute: "memberUid".into(), filter: String::new(), ..g };
        assert_eq!(group_filter(&g, "uid=bob,dc=x", "bob"), "(&(memberUid=bob))");
    }

    fn base() -> LdapConfig {
        LdapConfig {
            urls: vec!["ldap://127.0.0.1:389".into()],
            reader_dn: "cn=admin,dc=example,dc=org".into(),
            reader_password: "pw".into(),
            user_search: vec![UserSearch {
                base_dn: "dc=example,dc=org".into(),
                filter: String::new(),
                username_attribute: "uid".into(),
            }],
            ..LdapConfig::default()
        }
    }

    #[test]
    fn validation() {
        assert!(base().validate().is_ok());
        assert!(LdapConfig { urls: vec![], ..base() }.validate().is_err());
        assert!(LdapConfig { urls: vec!["http://x".into()], ..base() }.validate().is_err());
        assert!(LdapConfig { urls: vec!["ldaps://x:636".into()], start_tls: true, ..base() }.validate().is_err());
        assert!(LdapConfig { reader_dn: " ".into(), ..base() }.validate().is_err());
        assert!(LdapConfig { reader_dn: String::new(), anonymous_mode: true, ..base() }.validate().is_ok());
        let mut bad = base();
        bad.user_search[0].username_attribute = "uid)(x=*".into();
        assert!(bad.validate().is_err());
    }

    #[tokio::test]
    async fn empty_password_is_refused_before_any_network_access() {
        // The URL points nowhere: the check must happen first.
        let cfg = LdapConfig { urls: vec!["ldap://192.0.2.1:1".into()], ..base() };
        assert!(matches!(authenticate(&cfg, "alice", "").await, Err(LdapError::EmptyPassword)));
    }

    #[test]
    fn ca_pem_is_validated() {
        let cfg = LdapConfig { ca_pem: Some("not a certificate".into()), ..base() };
        assert!(matches!(cfg.tls_config(), Err(LdapError::Config(_))));
        assert!(base().tls_config().is_ok());
        assert!(LdapConfig { tls_skip_verify: true, ..base() }.tls_config().is_ok());
    }
}
