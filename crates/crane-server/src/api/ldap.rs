//! LDAP authentication settings, `POST /api/ldap/check` and the LDAP half of
//! `POST /api/auth` (ADR 0006).
//!
//! Settings live in the `ldap_settings` record; the reader password is a row of the
//! encrypted `secrets` table and is never returned. The method in use
//! (`AuthenticationMethod`, 1 internal / 2 LDAP) is part of the runtime settings.

use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use crane_auth::ldap::{GroupSearch, LdapConfig, LdapError, UserSearch};
use crane_compat::system::{
    LdapCheckPayload, LdapGroupSearchSettings, LdapSearchSettings, LdapSettings, LdapSettingsUpdate, LdapTlsConfig,
};
use crane_core::model::{GlobalRole, User};
use serde::{Deserialize, Serialize};

use super::auth::Auth;
use super::error::{ApiError, ApiResult, parse_body};
use crate::state::AppState;

pub(crate) const LDAP_SETTINGS: &str = "ldap_settings";
pub(crate) const SECRET_PURPOSE: &str = "ldap_reader_password";

/// `AuthenticationMethod` values.
pub const METHOD_INTERNAL: i64 = 1;
pub const METHOD_LDAP: i64 = 2;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredSearch {
    pub base_dn: String,
    #[serde(default)]
    pub filter: String,
    pub attribute: String,
}

/// The stored LDAP settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredLdap {
    #[serde(default)]
    pub urls: Vec<String>,
    #[serde(default)]
    pub start_tls: bool,
    #[serde(default)]
    pub tls_skip_verify: bool,
    #[serde(default)]
    pub ca_pem: String,
    #[serde(default)]
    pub anonymous_mode: bool,
    #[serde(default)]
    pub reader_dn: String,
    /// Row of the `secrets` table holding the encrypted reader password.
    #[serde(default)]
    pub password_secret: Option<i64>,
    #[serde(default)]
    pub user_search: Vec<StoredSearch>,
    #[serde(default)]
    pub group_search: Vec<StoredSearch>,
    #[serde(default)]
    pub auto_create_users: bool,
}

impl StoredLdap {
    pub fn to_compat(&self) -> LdapSettings {
        LdapSettings {
            anonymous_mode: self.anonymous_mode,
            reader_dn: self.reader_dn.clone(),
            url: self.urls.first().cloned().unwrap_or_default(),
            urls: self.urls.clone(),
            tls_config: LdapTlsConfig {
                tls: self.urls.iter().any(|u| u.starts_with("ldaps://")),
                tls_skip_verify: self.tls_skip_verify,
                tls_ca_cert: self.ca_pem.clone(),
            },
            start_tls: self.start_tls,
            search_settings: self
                .user_search
                .iter()
                .map(|s| LdapSearchSettings {
                    base_dn: s.base_dn.clone(),
                    filter: s.filter.clone(),
                    username_attribute: s.attribute.clone(),
                })
                .collect(),
            group_search_settings: self
                .group_search
                .iter()
                .map(|s| LdapGroupSearchSettings {
                    group_base_dn: s.base_dn.clone(),
                    group_filter: s.filter.clone(),
                    group_attribute: s.attribute.clone(),
                })
                .collect(),
            auto_create_users: self.auto_create_users,
            server_type: 0,
            password_set: self.password_secret.is_some(),
        }
    }
}

/// Stored settings merged with an update, and the new reader password if one was given.
#[derive(Clone)]
pub struct Merged {
    pub settings: StoredLdap,
    pub new_password: Option<String>,
}

pub(crate) fn normalize_url(u: &str, tls: bool) -> String {
    let u = u.trim().trim_end_matches('/');
    if u.contains("://") { u.to_owned() } else { format!("{}://{u}", if tls { "ldaps" } else { "ldap" }) }
}

/// Applies an update over the stored settings. The stored reader password is kept only
/// while the servers and the reader DN stay the same: otherwise it must be typed again,
/// so it can never be sent to a server it was not entered for.
pub fn merge(stored: &StoredLdap, u: LdapSettingsUpdate) -> ApiResult<Merged> {
    let mut s = stored.clone();
    let tls_flag = u.tlsconfig.as_ref().and_then(|t| t.tls).unwrap_or(false);
    let urls = u.urls.or_else(|| u.url.map(|x| vec![x]));
    if let Some(urls) = urls {
        s.urls = urls.iter().map(|x| normalize_url(x, tls_flag)).filter(|x| !x.ends_with("://")).collect();
    }
    if let Some(t) = u.tlsconfig {
        if let Some(v) = t.tlsskipverify {
            s.tls_skip_verify = v;
        }
        if let Some(ca) = t.tlscacert {
            s.ca_pem = ca.trim().to_owned();
        }
    }
    if let Some(v) = u.starttls {
        s.start_tls = v;
    }
    if let Some(v) = u.anonymousmode {
        s.anonymous_mode = v;
    }
    if let Some(v) = u.readerdn {
        s.reader_dn = v.trim().to_owned();
    }
    if let Some(list) = u.searchsettings {
        s.user_search = list
            .into_iter()
            .map(|x| StoredSearch {
                base_dn: x.basedn.trim().to_owned(),
                filter: x.filter.trim().to_owned(),
                attribute: x.usernameattribute.trim().to_owned(),
            })
            .filter(|x| !(x.base_dn.is_empty() && x.filter.is_empty() && x.attribute.is_empty()))
            .collect();
    }
    if let Some(list) = u.groupsearchsettings {
        s.group_search = list
            .into_iter()
            .map(|x| StoredSearch {
                base_dn: x.groupbasedn.trim().to_owned(),
                filter: x.groupfilter.trim().to_owned(),
                attribute: x.groupattribute.trim().to_owned(),
            })
            .filter(|x| !(x.base_dn.is_empty() && x.filter.is_empty() && x.attribute.is_empty()))
            .collect();
    }
    if let Some(v) = u.autocreateusers {
        s.auto_create_users = v;
    }
    let new_password = u.password.filter(|p| !p.is_empty());
    if new_password.is_none()
        && s.password_secret.is_some()
        && (s.urls != stored.urls || s.reader_dn != stored.reader_dn)
    {
        if s.anonymous_mode {
            s.password_secret = None;
        } else {
            return Err(ApiError::bad_request(
                "Enter the reader password again: the server URLs or the reader DN changed",
            ));
        }
    }
    Ok(Merged { settings: s, new_password })
}

pub async fn load(state: &AppState) -> StoredLdap {
    match state.store().setting::<StoredLdap>(LDAP_SETTINGS).await {
        Ok(Some(s)) => s,
        Ok(None) => StoredLdap::default(),
        Err(e) => {
            tracing::error!(error = %e, "unreadable LDAP settings");
            StoredLdap::default()
        }
    }
}

/// The client configuration; `password` overrides the stored reader password.
pub async fn client_config(state: &AppState, s: &StoredLdap, password: Option<&str>) -> ApiResult<LdapConfig> {
    let reader_password = match (password, s.password_secret) {
        (Some(p), _) => p.to_owned(),
        (None, Some(id)) => {
            let ct = state.store().secret(id).await?;
            let plain = state.secrets().decrypt(&ct).map_err(ApiError::internal)?;
            String::from_utf8(plain).map_err(ApiError::internal)?
        }
        (None, None) => String::new(),
    };
    Ok(LdapConfig {
        urls: s.urls.clone(),
        start_tls: s.start_tls,
        tls_skip_verify: s.tls_skip_verify,
        ca_pem: (!s.ca_pem.is_empty()).then(|| s.ca_pem.clone()),
        anonymous_mode: s.anonymous_mode,
        reader_dn: s.reader_dn.clone(),
        reader_password,
        user_search: s
            .user_search
            .iter()
            .map(|x| UserSearch {
                base_dn: x.base_dn.clone(),
                filter: x.filter.clone(),
                username_attribute: x.attribute.clone(),
            })
            .collect(),
        group_search: s
            .group_search
            .iter()
            .map(|x| GroupSearch {
                base_dn: x.base_dn.clone(),
                filter: x.filter.clone(),
                attribute: x.attribute.clone(),
            })
            .collect(),
        timeout: std::time::Duration::from_secs(10),
    })
}

/// Checks that settings are complete enough to switch LDAP on.
pub fn check_complete(m: &Merged) -> ApiResult<()> {
    let s = &m.settings;
    if s.user_search.is_empty() {
        return Err(ApiError::bad_request("LDAP needs at least one user search (base DN and username attribute)"));
    }
    if !s.anonymous_mode && m.new_password.is_none() && s.password_secret.is_none() {
        return Err(ApiError::bad_request("LDAP needs the reader password (or anonymous mode)"));
    }
    Ok(())
}

/// Validates the merged settings without network access.
pub fn validate(m: &Merged) -> ApiResult<()> {
    let s = &m.settings;
    let cfg = LdapConfig {
        urls: s.urls.clone(),
        start_tls: s.start_tls,
        anonymous_mode: s.anonymous_mode,
        reader_dn: s.reader_dn.clone(),
        user_search: s
            .user_search
            .iter()
            .map(|x| UserSearch {
                base_dn: x.base_dn.clone(),
                filter: x.filter.clone(),
                username_attribute: x.attribute.clone(),
            })
            .collect(),
        group_search: s
            .group_search
            .iter()
            .map(|x| GroupSearch {
                base_dn: x.base_dn.clone(),
                filter: x.filter.clone(),
                attribute: x.attribute.clone(),
            })
            .collect(),
        ..LdapConfig::default()
    };
    cfg.validate().map_err(|e| ApiError::bad_request(e.to_string()))?;
    if !s.ca_pem.is_empty() && !s.ca_pem.contains("-----BEGIN CERTIFICATE-----") {
        return Err(ApiError::bad_request("TLSCACert must be PEM certificate text"));
    }
    Ok(())
}

/// Persists merged settings (encrypting a new reader password) and returns them.
pub async fn save(state: &AppState, m: Merged) -> ApiResult<StoredLdap> {
    let mut s = m.settings;
    let mut obsolete = None;
    if let Some(pw) = m.new_password {
        let ct = state.secrets().encrypt(pw.as_bytes()).map_err(ApiError::internal)?;
        let id = state.store().put_secret(SECRET_PURPOSE, &ct).await?;
        obsolete = s.password_secret.replace(id);
    } else if s.password_secret.is_none() {
        // Anonymous mode dropped the password: remove the stored one too.
        obsolete = load(state).await.password_secret;
    }
    state.store().set_setting(LDAP_SETTINGS, &s).await?;
    if let Some(old) = obsolete
        && Some(old) != s.password_secret
    {
        let _ = state.store().delete_secret(old).await;
    }
    Ok(s)
}

/// `POST /api/ldap/check` (administrators) `{"LDAPSettings": {...}}`: binds with the
/// reader account of the given settings (merged over the stored ones). 204 on success.
pub async fn check(State(state): State<AppState>, auth: Auth, body: Bytes) -> ApiResult<StatusCode> {
    auth.require_admin()?;
    let p: LdapCheckPayload =
        if body.iter().all(u8::is_ascii_whitespace) { LdapCheckPayload::default() } else { parse_body(&body)? };
    let stored = load(&state).await;
    let m = merge(&stored, p.ldapsettings)?;
    validate(&m)?;
    let cfg = client_config(&state, &m.settings, m.new_password.as_deref()).await?;
    match crane_auth::ldap::test_connection(&cfg).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT),
        Err(e) => {
            tracing::info!(error = %e, "LDAP connection check failed");
            Err(ApiError::new(StatusCode::BAD_REQUEST, "Unable to connect to the LDAP server", e.to_string()))
        }
    }
}

/// Whether a local account keeps signing in with its local password while LDAP is on:
/// administrators that have one (the initial admin can never be locked out).
pub fn uses_local_password(rec: &crane_store::UserRecord) -> bool {
    rec.user.role == GlobalRole::Admin && rec.password_hash.is_some()
}

/// Outcome of an LDAP sign-in that did not succeed.
pub enum Denied {
    /// Wrong or unknown credentials (reason for the sign-in log).
    Credentials(&'static str),
    /// The directory could not be used.
    Unavailable(String),
}

/// Authenticates against the directory and returns the local user, creating it when
/// auto-create is on, and adds it to the teams named like its LDAP groups.
pub async fn sign_in(state: &AppState, username: &str, password: &str) -> Result<(User, String), Denied> {
    if password.is_empty() {
        return Err(Denied::Credentials("empty password"));
    }
    let stored = load(state).await;
    let cfg = client_config(state, &stored, None).await.map_err(|e| Denied::Unavailable(e.to_string()))?;
    let found = match crane_auth::ldap::authenticate(&cfg, username, password).await {
        Ok(u) => u,
        Err(LdapError::EmptyPassword) => return Err(Denied::Credentials("empty password")),
        Err(LdapError::UserNotFound) => return Err(Denied::Credentials("unknown LDAP user")),
        Err(LdapError::Ambiguous) => return Err(Denied::Credentials("ambiguous LDAP user")),
        Err(LdapError::InvalidCredentials) => return Err(Denied::Credentials("bad password")),
        Err(e) => return Err(Denied::Unavailable(e.to_string())),
    };
    let store = state.store();
    let existing = match store.user_by_username(username).await {
        Ok(r) => Some(r),
        Err(crane_store::StoreError::NotFound) => match store.user_by_username(&found.username).await {
            Ok(r) => Some(r),
            Err(crane_store::StoreError::NotFound) => None,
            Err(e) => return Err(Denied::Unavailable(e.to_string())),
        },
        Err(e) => return Err(Denied::Unavailable(e.to_string())),
    };
    let user = match existing {
        // An account already bound to a single sign-on identity belongs to that
        // provider: a directory entry with the same name must not take it over.
        Some(r) if sso_bound(state, r.user.id).await? => {
            return Err(Denied::Credentials("account is linked to single sign-on"));
        }
        Some(r) => r.user,
        None if stored.auto_create_users => {
            let u = store
                .create_user(crane_store::NewUser {
                    id: None,
                    username: found.username.clone(),
                    password_hash: None,
                    role: GlobalRole::User,
                })
                .await
                .map_err(|e| Denied::Unavailable(e.to_string()))?;
            tracing::info!(username = %u.username, dn = %found.dn, "user created from LDAP");
            u
        }
        None => return Err(Denied::Credentials("LDAP user not provisioned (auto-create is off)")),
    };
    if !found.groups.is_empty()
        && let Err(e) = sync_teams(state, user.id, &found.groups).await
    {
        tracing::warn!(error = %e, "LDAP group to team sync failed");
    }
    Ok((user, found.dn))
}

/// Whether the user has a single sign-on identity whose provider subject is pinned.
async fn sso_bound(state: &AppState, user_id: i64) -> Result<bool, Denied> {
    let ids = state.store().sso_identities().await.map_err(|e| Denied::Unavailable(e.to_string()))?;
    Ok(ids.iter().any(|i| i.user_id == user_id && i.subject.is_some()))
}

/// Adds the user to every team named like one of its LDAP groups (case-insensitive).
/// Memberships are only added, never removed, and an existing leader keeps that role.
async fn sync_teams(state: &AppState, user_id: i64, groups: &[String]) -> Result<(), crane_store::StoreError> {
    let store = state.store();
    let current = store.teams_of(user_id).await?;
    for t in store.teams().await? {
        if !current.contains(&t.id) && groups.iter().any(|g| g.eq_ignore_ascii_case(&t.name)) {
            store.add_team_member(t.id, user_id, false).await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crane_compat::system::{LdapSearchUpdate, LdapTlsUpdate};

    fn stored() -> StoredLdap {
        StoredLdap {
            urls: vec!["ldap://dir:389".into()],
            reader_dn: "cn=reader".into(),
            password_secret: Some(7),
            user_search: vec![StoredSearch { base_dn: "dc=x".into(), filter: String::new(), attribute: "uid".into() }],
            ..StoredLdap::default()
        }
    }

    #[test]
    fn urls_get_a_scheme() {
        let m = merge(
            &StoredLdap::default(),
            LdapSettingsUpdate {
                urls: Some(vec!["dir:636".into(), " ".into()]),
                tlsconfig: Some(LdapTlsUpdate { tls: Some(true), ..LdapTlsUpdate::default() }),
                ..LdapSettingsUpdate::default()
            },
        )
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(m.settings.urls, vec!["ldaps://dir:636".to_owned()]);
        let m = merge(
            &StoredLdap::default(),
            LdapSettingsUpdate { url: Some("dir:389".into()), ..LdapSettingsUpdate::default() },
        )
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(m.settings.urls, vec!["ldap://dir:389".to_owned()]);
    }

    #[test]
    fn stored_password_follows_server_and_reader() {
        // Unrelated change: the stored password stays.
        let m = merge(&stored(), LdapSettingsUpdate { autocreateusers: Some(true), ..LdapSettingsUpdate::default() })
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(m.settings.password_secret, Some(7));
        assert!(m.new_password.is_none());
        // New server without the password: refused.
        let r = merge(
            &stored(),
            LdapSettingsUpdate { urls: Some(vec!["ldap://evil:389".into()]), ..LdapSettingsUpdate::default() },
        );
        assert!(r.is_err());
        // New reader DN with the password: accepted.
        let m = merge(
            &stored(),
            LdapSettingsUpdate {
                readerdn: Some("cn=other".into()),
                password: Some("pw".into()),
                ..LdapSettingsUpdate::default()
            },
        )
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(m.new_password.as_deref(), Some("pw"));
        // Search entries are replaced as a whole; blank ones are dropped.
        let m = merge(
            &stored(),
            LdapSettingsUpdate {
                searchsettings: Some(vec![LdapSearchUpdate::default()]),
                ..LdapSettingsUpdate::default()
            },
        )
        .unwrap_or_else(|e| panic!("{e}"));
        assert!(m.settings.user_search.is_empty());
        assert!(check_complete(&m).is_err());
    }

    #[test]
    fn compat_view_hides_the_password() {
        let v = serde_json::to_value(stored().to_compat()).unwrap_or_default();
        assert_eq!(v["URLs"][0], "ldap://dir:389");
        assert_eq!(v["PasswordSet"], true);
        assert!(v.get("Password").is_none());
        assert_eq!(v["SearchSettings"][0]["UserNameAttribute"], "uid");
    }
}
