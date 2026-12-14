//! OAuth2 / OpenID Connect login with GitHub, Google and one generic OpenID Connect
//! provider (ADR 0006).
//!
//! Authorization-code flow with PKCE (S256) and `state`; Google additionally uses a
//! `nonce`. The provider returns a [`ProviderIdentity`] with **verified** emails only;
//! the allow-list decision is [`crate::sso::decide`].
//!
//! Google's ID token is received directly from its token endpoint over TLS in exchange
//! for our client secret, so, as OpenID Connect Core 3.1.3.7 permits, TLS server
//! validation stands in for the signature check; issuer, audience, expiry and nonce are
//! still verified.

use base64::Engine;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::sso::ProviderIdentity;

#[derive(Debug, thiserror::Error)]
pub enum OAuthError {
    #[error("provider request failed: {0}")]
    Http(String),
    #[error("provider returned an error: {0}")]
    Provider(String),
    #[error("invalid identity token: {0}")]
    IdToken(&'static str),
}

impl From<reqwest::Error> for OAuthError {
    fn from(e: reqwest::Error) -> Self {
        OAuthError::Http(e.without_url().to_string())
    }
}

/// Supported providers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderKind {
    GitHub,
    Google,
    /// Any OpenID Connect provider (Keycloak, Authentik, Entra ID, ...), configured by
    /// issuer; endpoints come from its discovery document.
    Oidc,
}

impl ProviderKind {
    pub fn id(self) -> &'static str {
        match self {
            ProviderKind::GitHub => "github",
            ProviderKind::Google => "google",
            ProviderKind::Oidc => "oidc",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "github" => Some(ProviderKind::GitHub),
            "google" => Some(ProviderKind::Google),
            "oidc" => Some(ProviderKind::Oidc),
            _ => None,
        }
    }
}

/// Endpoints of a provider (overridable for tests).
#[derive(Debug, Clone)]
pub struct Endpoints {
    pub authorize: String,
    pub token: String,
    /// GitHub: API base (`https://api.github.com`). Google: expected issuer.
    pub api_or_issuer: String,
}

impl Endpoints {
    pub fn github() -> Self {
        Self {
            authorize: "https://github.com/login/oauth/authorize".into(),
            token: "https://github.com/login/oauth/access_token".into(),
            api_or_issuer: "https://api.github.com".into(),
        }
    }

    pub fn google() -> Self {
        Self {
            authorize: "https://accounts.google.com/o/oauth2/v2/auth".into(),
            token: "https://oauth2.googleapis.com/token".into(),
            api_or_issuer: "https://accounts.google.com".into(),
        }
    }
}

/// A configured provider.
#[derive(Debug, Clone)]
pub struct Provider {
    pub kind: ProviderKind,
    pub client_id: String,
    pub client_secret: String,
    pub redirect_uri: String,
    pub endpoints: Endpoints,
    /// Google Workspace: only accept accounts of this hosted domain (`hd` claim).
    pub hosted_domain: Option<String>,
    /// Name shown on the login button (generic OIDC).
    pub display_name: Option<String>,
    /// Scopes requested (generic OIDC); `openid email` when empty.
    pub scopes: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Discovery {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
}

/// Reads an OpenID Connect discovery document and checks it belongs to `issuer`.
pub async fn discover(http: &reqwest::Client, issuer: &str) -> Result<Endpoints, OAuthError> {
    let issuer = issuer.trim_end_matches('/');
    let url = format!("{issuer}/.well-known/openid-configuration");
    let d: Discovery = http.get(url).send().await?.error_for_status()?.json().await?;
    if d.issuer.trim_end_matches('/') != issuer {
        return Err(OAuthError::Provider(format!("discovery issuer {} does not match {issuer}", d.issuer)));
    }
    Ok(Endpoints { authorize: d.authorization_endpoint, token: d.token_endpoint, api_or_issuer: d.issuer })
}

/// Per-login secrets kept (encrypted) in a short-lived cookie between redirect and callback.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
pub struct LoginState {
    pub provider: String,
    pub state: String,
    pub verifier: String,
    pub nonce: String,
    pub expires: u64,
    /// GitHub: `read:org` was requested, so the identity lists the user's organisations
    /// (only when an enabled organisation rule exists).
    #[serde(default)]
    pub orgs: bool,
}

impl LoginState {
    pub fn new(provider: ProviderKind, now: u64) -> Self {
        Self {
            provider: provider.id().into(),
            state: crate::random_token(),
            verifier: crate::random_token(),
            nonce: crate::random_token(),
            expires: now + 600,
            orgs: false,
        }
    }
}

/// PKCE S256 challenge for a verifier.
pub fn pkce_challenge(verifier: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

impl Provider {
    /// URL to redirect the browser to.
    pub fn authorize_url(&self, s: &LoginState) -> String {
        let mut url = url::Url::parse(&self.endpoints.authorize).expect("static provider URL");
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("client_id", &self.client_id)
                .append_pair("redirect_uri", &self.redirect_uri)
                .append_pair("response_type", "code")
                .append_pair("state", &s.state)
                .append_pair("code_challenge", &pkce_challenge(&s.verifier))
                .append_pair("code_challenge_method", "S256");
            match self.kind {
                ProviderKind::GitHub => {
                    let scope = if s.orgs { "read:user user:email read:org" } else { "read:user user:email" };
                    q.append_pair("scope", scope).append_pair("allow_signup", "false");
                }
                ProviderKind::Google => {
                    q.append_pair("scope", "openid email")
                        .append_pair("nonce", &s.nonce)
                        .append_pair("prompt", "select_account");
                    if let Some(hd) = &self.hosted_domain {
                        q.append_pair("hd", hd);
                    }
                }
                ProviderKind::Oidc => {
                    let scope = self.scopes.as_deref().filter(|s| !s.trim().is_empty()).unwrap_or("openid email");
                    q.append_pair("scope", scope).append_pair("nonce", &s.nonce);
                }
            }
        }
        url.into()
    }

    /// Exchanges the authorization code and returns the verified identity.
    pub async fn exchange(
        &self,
        http: &reqwest::Client,
        code: &str,
        s: &LoginState,
        now: u64,
    ) -> Result<ProviderIdentity, OAuthError> {
        let tok: TokenResponse = http
            .post(&self.endpoints.token)
            .header(reqwest::header::ACCEPT, "application/json")
            .form(&[
                ("client_id", self.client_id.as_str()),
                ("client_secret", self.client_secret.as_str()),
                ("code", code),
                ("redirect_uri", self.redirect_uri.as_str()),
                ("grant_type", "authorization_code"),
                ("code_verifier", s.verifier.as_str()),
            ])
            .send()
            .await?
            .json()
            .await?;
        if let Some(err) = tok.error {
            return Err(OAuthError::Provider(err));
        }
        match self.kind {
            ProviderKind::GitHub => {
                let access = tok.access_token.ok_or(OAuthError::Provider("no access token".into()))?;
                self.github_identity(http, &access, s.orgs).await
            }
            ProviderKind::Google | ProviderKind::Oidc => {
                let id_token = tok.id_token.ok_or(OAuthError::Provider("no id_token".into()))?;
                let mut id = google_identity(
                    &id_token,
                    &self.client_id,
                    &self.endpoints.api_or_issuer,
                    &s.nonce,
                    self.hosted_domain.as_deref(),
                    now,
                )?;
                id.provider = self.kind.id().into();
                Ok(id)
            }
        }
    }

    async fn github_identity(
        &self,
        http: &reqwest::Client,
        access: &str,
        orgs: bool,
    ) -> Result<ProviderIdentity, OAuthError> {
        let api = &self.endpoints.api_or_issuer;
        let get = |path: &str| {
            http.get(format!("{api}{path}"))
                .bearer_auth(access)
                .header(reqwest::header::ACCEPT, "application/vnd.github+json")
                .header(reqwest::header::USER_AGENT, "container-crane")
        };
        let user: GitHubUser = get("/user").send().await?.error_for_status()?.json().await?;
        let emails: Vec<GitHubEmail> = get("/user/emails").send().await?.error_for_status()?.json().await?;
        let mut id = github_identity_from(user, emails);
        if orgs {
            let list: Vec<GitHubOrg> = get("/user/orgs?per_page=100").send().await?.error_for_status()?.json().await?;
            id.orgs = list.into_iter().map(|o| o.login.to_lowercase()).collect();
        }
        Ok(id)
    }
}

#[derive(Debug, Deserialize)]
struct TokenResponse {
    access_token: Option<String>,
    id_token: Option<String>,
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GitHubUser {
    id: u64,
}

#[derive(Debug, Deserialize)]
struct GitHubOrg {
    login: String,
}

#[derive(Debug, Deserialize)]
struct GitHubEmail {
    email: String,
    verified: bool,
    #[serde(default)]
    primary: bool,
}

fn github_identity_from(user: GitHubUser, mut emails: Vec<GitHubEmail>) -> ProviderIdentity {
    emails.sort_by_key(|e| !e.primary);
    ProviderIdentity {
        provider: "github".into(),
        subject: user.id.to_string(),
        verified_emails: emails.into_iter().filter(|e| e.verified).map(|e| e.email).collect(),
        orgs: vec![],
    }
}

#[derive(Debug, Deserialize)]
struct GoogleClaims {
    iss: String,
    aud: serde_json::Value,
    sub: String,
    exp: u64,
    #[serde(default)]
    nonce: Option<String>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    email_verified: Option<serde_json::Value>,
    #[serde(default)]
    hd: Option<String>,
}

/// Validates the claims of an ID token received from the token endpoint (Google or a
/// generic OpenID Connect provider).
pub fn google_identity(
    id_token: &str,
    client_id: &str,
    issuer: &str,
    nonce: &str,
    hosted_domain: Option<&str>,
    now: u64,
) -> Result<ProviderIdentity, OAuthError> {
    let payload = id_token.split('.').nth(1).ok_or(OAuthError::IdToken("malformed"))?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .map_err(|_| OAuthError::IdToken("malformed"))?;
    let c: GoogleClaims = serde_json::from_slice(&bytes).map_err(|_| OAuthError::IdToken("malformed"))?;
    let issuer_ok = c.iss == issuer || (issuer == "https://accounts.google.com" && c.iss == "accounts.google.com");
    if !issuer_ok {
        return Err(OAuthError::IdToken("issuer"));
    }
    let aud_ok = match &c.aud {
        serde_json::Value::String(a) => a == client_id,
        serde_json::Value::Array(a) => a.iter().any(|v| v.as_str() == Some(client_id)),
        _ => false,
    };
    if !aud_ok {
        return Err(OAuthError::IdToken("audience"));
    }
    if c.exp <= now {
        return Err(OAuthError::IdToken("expired"));
    }
    if c.nonce.as_deref() != Some(nonce) {
        return Err(OAuthError::IdToken("nonce"));
    }
    if let Some(hd) = hosted_domain
        && c.hd.as_deref() != Some(hd)
    {
        return Err(OAuthError::IdToken("hosted domain"));
    }
    let verified = matches!(&c.email_verified, Some(serde_json::Value::Bool(true)))
        || matches!(&c.email_verified, Some(serde_json::Value::String(s)) if s == "true");
    let verified_emails = match (c.email, verified) {
        (Some(e), true) => vec![e],
        _ => vec![],
    };
    Ok(ProviderIdentity { provider: "google".into(), subject: c.sub, verified_emails, orgs: vec![] })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn token(claims: serde_json::Value) -> String {
        let e = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        format!("{}.{}.sig", e.encode(br#"{"alg":"RS256"}"#), e.encode(claims.to_string()))
    }

    fn good() -> serde_json::Value {
        json!({"iss": "https://accounts.google.com", "aud": "cid", "sub": "123", "exp": 2000,
               "nonce": "n", "email": "ana@corp.com", "email_verified": true, "hd": "corp.com"})
    }

    const ISS: &str = "https://accounts.google.com";

    #[test]
    fn google_valid_token() {
        let id = google_identity(&token(good()), "cid", ISS, "n", Some("corp.com"), 1000).unwrap();
        assert_eq!(id.subject, "123");
        assert_eq!(id.verified_emails, vec!["ana@corp.com"]);
    }

    #[test]
    fn google_rejections() {
        let check = |patch: serde_json::Value, hd: Option<&str>| {
            let mut c = good();
            for (k, v) in patch.as_object().unwrap() {
                c[k] = v.clone();
            }
            google_identity(&token(c), "cid", ISS, "n", hd, 1000)
        };
        assert!(matches!(check(json!({"aud": "other"}), None), Err(OAuthError::IdToken("audience"))));
        assert!(matches!(check(json!({"iss": "https://evil"}), None), Err(OAuthError::IdToken("issuer"))));
        assert!(matches!(check(json!({"exp": 999}), None), Err(OAuthError::IdToken("expired"))));
        assert!(matches!(check(json!({"nonce": "x"}), None), Err(OAuthError::IdToken("nonce"))));
        assert!(matches!(
            check(json!({"hd": "other.com"}), Some("corp.com")),
            Err(OAuthError::IdToken("hosted domain"))
        ));
        // Unverified email: identity returned without emails, so the allow-list rejects it.
        assert!(check(json!({"email_verified": false}), None).unwrap().verified_emails.is_empty());
        assert!(google_identity("garbage", "cid", ISS, "n", None, 1000).is_err());
    }

    #[test]
    fn github_only_verified_emails_primary_first() {
        let id = github_identity_from(
            GitHubUser { id: 42 },
            vec![
                GitHubEmail { email: "b@x.com".into(), verified: true, primary: false },
                GitHubEmail { email: "u@x.com".into(), verified: false, primary: false },
                GitHubEmail { email: "a@x.com".into(), verified: true, primary: true },
            ],
        );
        assert_eq!(id.subject, "42");
        assert_eq!(id.verified_emails, vec!["a@x.com", "b@x.com"]);
    }

    #[test]
    fn authorize_url_has_pkce_and_state() {
        let p = Provider {
            kind: ProviderKind::Google,
            client_id: "cid".into(),
            client_secret: "s".into(),
            redirect_uri: "https://crane.example.com/api/auth/oauth/google/callback".into(),
            endpoints: Endpoints::google(),
            hosted_domain: Some("corp.com".into()),
            display_name: None,
            scopes: None,
        };
        let s = LoginState::new(ProviderKind::Google, 0);
        let u = url::Url::parse(&p.authorize_url(&s)).unwrap();
        let q: std::collections::HashMap<_, _> = u.query_pairs().into_owned().collect();
        assert_eq!(q["code_challenge"], pkce_challenge(&s.verifier));
        assert_eq!(q["code_challenge_method"], "S256");
        assert_eq!(q["state"], s.state);
        assert_eq!(q["nonce"], s.nonce);
        assert_eq!(q["hd"], "corp.com");
    }

    #[test]
    fn pkce_rfc7636_vector() {
        assert_eq!(
            pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }
}
