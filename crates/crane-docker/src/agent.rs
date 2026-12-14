//! Client side of the reference **standard agent** protocol (ADR 0010), so existing
//! agents keep working after a migration.
//!
//! Every request carries `X-PortainerAgent-PublicKey` (hex of the DER SubjectPublicKeyInfo
//! of our ECDSA P-256 key) and `X-PortainerAgent-Signature` (base64, standard alphabet,
//! no padding, of the raw `r || s` signature over the MD5 digest of the agent secret, or
//! of the constant `Portainer-App` when the agent has none). The agent serves TLS with a
//! self-signed certificate: we pin its SHA-256 on first contact.

use std::sync::Arc;

use base64::Engine as _;
use md5::{Digest as _, Md5};
use p256::ecdsa::signature::hazmat::PrehashSigner;
use p256::ecdsa::{Signature, SigningKey};
use p256::pkcs8::EncodePublicKey;
use sha2::Sha256;

/// Message signed when the agent runs without `AGENT_SECRET`.
pub const DEFAULT_MESSAGE: &str = "Portainer-App";
pub const HEADER_PUBLIC_KEY: &str = "X-PortainerAgent-PublicKey";
pub const HEADER_SIGNATURE: &str = "X-PortainerAgent-Signature";
pub const HEADER_TARGET: &str = "X-PortainerAgent-Target";
/// Response header carrying the agent version (every response, `/ping` included).
pub const HEADER_VERSION: &str = "Portainer-Agent";
/// Response header carrying the platform the agent runs on (`1` Docker, `2` Kubernetes).
pub const HEADER_PLATFORM: &str = "Portainer-Agent-Platform";
/// Path prefix under which the agent proxies the Kubernetes API (with its own service
/// account) when it runs on Kubernetes.
pub const KUBERNETES_PREFIX: &str = "/kubernetes";

/// Platform an agent reports in [`HEADER_PLATFORM`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentPlatform {
    Docker,
    Kubernetes,
}

/// What an agent's unauthenticated `GET /ping` (204) tells about it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AgentInfo {
    pub version: Option<String>,
    /// `None` when the header is missing or has an unknown value.
    pub platform: Option<AgentPlatform>,
}

impl AgentInfo {
    pub fn from_headers(h: &http::HeaderMap) -> Self {
        let get = |k: &str| h.get(k).and_then(|v| v.to_str().ok()).map(|v| v.trim().to_owned());
        let platform = match get(HEADER_PLATFORM).as_deref() {
            Some("1") => Some(AgentPlatform::Docker),
            Some("2") => Some(AgentPlatform::Kubernetes),
            _ => None,
        };
        Self { version: get(HEADER_VERSION).filter(|v| !v.is_empty()), platform }
    }
}

/// `GET /ping` over the pinned TLS connection.
pub async fn ping(host: &str, port: u16, pin_sha256: &str) -> Result<AgentInfo, AgentError> {
    use http_body_util::Empty;
    let addr = crate::engine::EngineAddr::Tcp { host: host.to_owned(), port };
    let tls = crate::engine::EngineTls::pinned(pin_sha256, host).map_err(|e| AgentError::Connect(e.to_string()))?;
    let client = crate::engine::client::<Empty<bytes::Bytes>>(&addr, Some(tls));
    let req = http::Request::get(format!("{}/ping", addr.base()))
        .body(Empty::new())
        .map_err(|e| AgentError::Connect(e.to_string()))?;
    let res = tokio::time::timeout(std::time::Duration::from_secs(10), client.request(req))
        .await
        .map_err(|_| AgentError::Connect("timed out".into()))?
        .map_err(|e| AgentError::Connect(e.to_string()))?;
    if !res.status().is_success() {
        return Err(AgentError::Connect(format!("ping answered {}", res.status())));
    }
    Ok(AgentInfo::from_headers(res.headers()))
}

#[derive(Debug, thiserror::Error)]
pub enum AgentError {
    #[error("invalid agent key: {0}")]
    Key(String),
    #[error("cannot reach the agent: {0}")]
    Connect(String),
}

/// Signing identity presented to agents.
#[derive(Clone)]
pub struct AgentSigner {
    key: SigningKey,
}

impl std::fmt::Debug for AgentSigner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentSigner").field("public_key", &self.public_key_hex()).finish()
    }
}

impl AgentSigner {
    /// New random key.
    pub fn generate() -> Result<Self, AgentError> {
        loop {
            let mut bytes = [0u8; 32];
            getrandom::fill(&mut bytes).map_err(|e| AgentError::Key(e.to_string()))?;
            if let Ok(key) = SigningKey::from_slice(&bytes) {
                return Ok(Self { key });
            }
        }
    }

    /// PEM private key, SEC1 or PKCS#8 inside any `-----BEGIN ...-----` label (the
    /// reference's `portainer.key` is SEC1 DER under a generic label).
    pub fn from_pem(pem: &str) -> Result<Self, AgentError> {
        use p256::elliptic_curve::SecretKey;
        use p256::pkcs8::DecodePrivateKey;
        let body: String = pem
            .lines()
            .map(str::trim)
            .skip_while(|l| !l.starts_with("-----BEGIN"))
            .skip(1)
            .take_while(|l| !l.starts_with("-----END"))
            .filter(|l| !l.contains(':'))
            .collect();
        let der = base64::engine::general_purpose::STANDARD
            .decode(body.as_bytes())
            .map_err(|e| AgentError::Key(format!("not a PEM private key: {e}")))?;
        let secret: SecretKey<p256::NistP256> = SecretKey::from_sec1_der(&der)
            .or_else(|_| SecretKey::from_pkcs8_der(&der))
            .map_err(|_| AgentError::Key("not a P-256 private key".into()))?;
        Ok(Self { key: SigningKey::from(secret) })
    }

    pub fn to_pem(&self) -> Result<String, AgentError> {
        use p256::elliptic_curve::SecretKey;
        let secret: SecretKey<p256::NistP256> = SecretKey::from(&self.key);
        Ok(secret.to_sec1_pem(Default::default()).map_err(|e| AgentError::Key(e.to_string()))?.to_string())
    }

    pub fn public_key_hex(&self) -> String {
        self.key
            .verifying_key()
            .to_public_key_der()
            .map(|d| d.as_bytes().iter().map(|b| format!("{b:02x}")).collect())
            .unwrap_or_default()
    }

    /// Signature header value for `secret` (or the default message).
    pub fn signature(&self, secret: Option<&str>) -> Result<String, AgentError> {
        let digest = Md5::digest(secret.unwrap_or(DEFAULT_MESSAGE).as_bytes());
        let sig: Signature = self.key.sign_prehash(&digest).map_err(|e| AgentError::Key(e.to_string()))?;
        Ok(base64::engine::general_purpose::STANDARD_NO_PAD.encode(sig.to_bytes()))
    }

    /// Both authentication headers.
    pub fn headers(&self, secret: Option<&str>) -> Result<[(&'static str, String); 2], AgentError> {
        Ok([(HEADER_PUBLIC_KEY, self.public_key_hex()), (HEADER_SIGNATURE, self.signature(secret)?)])
    }
}

/// Accepts any certificate (used once, to read the agent's certificate for pinning).
#[derive(Debug)]
struct Capture(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for Capture {
    fn verify_server_cert(
        &self,
        _: &rustls_pki_types::CertificateDer<'_>,
        _: &[rustls_pki_types::CertificateDer<'_>],
        _: &rustls_pki_types::ServerName<'_>,
        _: &[u8],
        _: rustls_pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        m: &[u8],
        c: &rustls_pki_types::CertificateDer<'_>,
        d: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(m, c, d, &self.0.signature_verification_algorithms)
    }
    fn verify_tls13_signature(
        &self,
        m: &[u8],
        c: &rustls_pki_types::CertificateDer<'_>,
        d: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(m, c, d, &self.0.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// Connects once and returns the hex SHA-256 of the agent's leaf certificate.
pub async fn fetch_certificate_sha256(host: &str, port: u16) -> Result<String, AgentError> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|e| AgentError::Connect(e.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Capture(provider)))
        .with_no_client_auth();
    let tcp = tokio::net::TcpStream::connect((host, port)).await.map_err(|e| AgentError::Connect(e.to_string()))?;
    let name =
        rustls_pki_types::ServerName::try_from(host.to_owned()).map_err(|e| AgentError::Connect(e.to_string()))?;
    let tls = tokio_rustls::TlsConnector::from(Arc::new(config))
        .connect(name, tcp)
        .await
        .map_err(|e| AgentError::Connect(e.to_string()))?;
    let leaf = tls
        .get_ref()
        .1
        .peer_certificates()
        .and_then(|c| c.first())
        .ok_or_else(|| AgentError::Connect("no certificate presented".into()))?;
    Ok(Sha256::digest(leaf.as_ref()).iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::ecdsa::VerifyingKey;
    use p256::ecdsa::signature::hazmat::PrehashVerifier;
    use p256::pkcs8::DecodePublicKey;

    #[test]
    fn signature_verifies_over_the_md5_digest() {
        let s = AgentSigner::generate().unwrap();
        let [(_, pk_hex), (_, sig_b64)] = s.headers(None).unwrap();
        let der: Vec<u8> =
            (0..pk_hex.len()).step_by(2).map(|i| u8::from_str_radix(&pk_hex[i..i + 2], 16).unwrap()).collect();
        let vk = VerifyingKey::from_public_key_der(&der).unwrap();
        let raw = base64::engine::general_purpose::STANDARD_NO_PAD.decode(&sig_b64).unwrap();
        assert_eq!(raw.len(), 64);
        let sig = Signature::from_slice(&raw).unwrap();
        vk.verify_prehash(&Md5::digest(b"Portainer-App"), &sig).unwrap();
        assert!(vk.verify_prehash(&Md5::digest(b"other"), &sig).is_err());
        assert!(!sig_b64.ends_with('='));
    }

    #[test]
    fn platform_from_ping_headers() {
        let mut h = http::HeaderMap::new();
        assert_eq!(AgentInfo::from_headers(&h), AgentInfo::default());
        h.insert("portainer-agent", "2.27.9".parse().unwrap());
        h.insert("portainer-agent-platform", "2".parse().unwrap());
        let i = AgentInfo::from_headers(&h);
        assert_eq!(i.version.as_deref(), Some("2.27.9"));
        assert_eq!(i.platform, Some(AgentPlatform::Kubernetes));
        h.insert("portainer-agent-platform", "1".parse().unwrap());
        assert_eq!(AgentInfo::from_headers(&h).platform, Some(AgentPlatform::Docker));
        h.insert("portainer-agent-platform", "9".parse().unwrap());
        assert_eq!(AgentInfo::from_headers(&h).platform, None);
    }

    #[test]
    fn pem_round_trip() {
        let s = AgentSigner::generate().unwrap();
        let pem = s.to_pem().unwrap();
        assert!(pem.contains("BEGIN EC PRIVATE KEY"));
        assert_eq!(AgentSigner::from_pem(&pem).unwrap().public_key_hex(), s.public_key_hex());
        assert!(AgentSigner::from_pem("junk").is_err());
        // SEC1 DER under a generic label is accepted too.
        let relabelled = pem.replace("EC PRIVATE KEY", "PRIVATE KEY");
        assert_eq!(AgentSigner::from_pem(&relabelled).unwrap().public_key_hex(), s.public_key_hex());
    }
}
