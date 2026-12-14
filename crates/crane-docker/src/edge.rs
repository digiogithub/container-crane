//! Pure helpers of the reference **edge agent** protocol (ADR 0010): the edge key the
//! agent is started with, and the tunnel credentials it receives in its poll answer.
//!
//! - Edge key: base64 (standard alphabet, no padding) of
//!   `server_url|tunnel_addr|tunnel_fingerprint|environment_id`.
//! - Credentials: `user:password` for the tunnel's SSH login, sealed with AES-256-GCM
//!   whose 32-byte key is the lowercase hex MD5 digest of the agent's edge ID (as ASCII);
//!   the 12-byte nonce comes first, then ciphertext and tag; the whole is base64
//!   (standard alphabet, no padding).

use aes_gcm::aead::Aead;
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use base64::Engine as _;
use md5::{Digest as _, Md5};
use sha2::Sha256;

/// Request header carrying the agent's edge ID (polls and every edge call).
pub const HEADER_EDGE_ID: &str = "X-PortainerAgent-EdgeID";
/// Request header carrying the polling agent's platform (`1` Docker, `2` Kubernetes,
/// `3` Podman).
pub const HEADER_EDGE_PLATFORM: &str = "Portainer-Agent-Platform";
/// Request header carrying the polling agent's version.
pub const HEADER_EDGE_VERSION: &str = "Portainer-Agent";

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum EdgeError {
    #[error("invalid edge key")]
    Key,
    #[error("cannot seal the tunnel credentials")]
    Seal,
    #[error("cannot open the tunnel credentials")]
    Open,
}

/// What an edge key tells the agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EdgeKey {
    /// Base URL the agent polls (`https://crane.example.com`).
    pub server_url: String,
    /// `host:port` of the tunnel server.
    pub tunnel_addr: String,
    /// SHA-256 fingerprint of the tunnel server's SSH host key (base64, padded).
    pub fingerprint: String,
    pub environment_id: i64,
}

impl EdgeKey {
    pub fn encode(&self) -> String {
        let raw = format!("{}|{}|{}|{}", self.server_url, self.tunnel_addr, self.fingerprint, self.environment_id);
        base64::engine::general_purpose::STANDARD_NO_PAD.encode(raw)
    }

    pub fn decode(key: &str) -> Result<Self, EdgeError> {
        let raw = base64::engine::general_purpose::STANDARD_NO_PAD.decode(key.trim()).map_err(|_| EdgeError::Key)?;
        let raw = String::from_utf8(raw).map_err(|_| EdgeError::Key)?;
        let parts: Vec<&str> = raw.split('|').collect();
        let [url, addr, fp, id] = parts.as_slice() else { return Err(EdgeError::Key) };
        Ok(Self {
            server_url: (*url).to_owned(),
            tunnel_addr: (*addr).to_owned(),
            fingerprint: (*fp).to_owned(),
            environment_id: id.parse().map_err(|_| EdgeError::Key)?,
        })
    }
}

fn cipher(edge_id: &str) -> Aes256Gcm {
    let hex: String = Md5::digest(edge_id.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
    let key: [u8; 32] = hex.as_bytes().try_into().unwrap_or([0; 32]);
    Aes256Gcm::new(&key.into())
}

/// Seals `credentials` for the agent whose edge ID is `edge_id`.
pub fn seal_credentials(credentials: &str, edge_id: &str) -> Result<String, EdgeError> {
    let mut nonce = [0u8; 12];
    getrandom::fill(&mut nonce).map_err(|_| EdgeError::Seal)?;
    let ct = cipher(edge_id).encrypt(&Nonce::from(nonce), credentials.as_bytes()).map_err(|_| EdgeError::Seal)?;
    let mut out = nonce.to_vec();
    out.extend_from_slice(&ct);
    Ok(base64::engine::general_purpose::STANDARD_NO_PAD.encode(out))
}

/// Opens credentials sealed by [`seal_credentials`] (what the agent does).
pub fn open_credentials(sealed: &str, edge_id: &str) -> Result<String, EdgeError> {
    let raw = base64::engine::general_purpose::STANDARD_NO_PAD.decode(sealed).map_err(|_| EdgeError::Open)?;
    if raw.len() < 12 {
        return Err(EdgeError::Open);
    }
    let (nonce, ct) = raw.split_at(12);
    let nonce: [u8; 12] = nonce.try_into().map_err(|_| EdgeError::Open)?;
    let plain = cipher(edge_id).decrypt(&Nonce::from(nonce), ct).map_err(|_| EdgeError::Open)?;
    String::from_utf8(plain).map_err(|_| EdgeError::Open)
}

/// Entity tag of a poll answer: the agent caches answers by tag and sends back every
/// tag it holds, comma-separated, in `If-None-Match`; a 304 names the matching one.
pub fn etag(body: &[u8]) -> String {
    Sha256::digest(body).iter().take(16).map(|b| format!("{b:02x}")).collect()
}

/// Whether `If-None-Match` (a comma-separated list) holds `tag`.
pub fn if_none_match_hits(header: Option<&str>, tag: &str) -> bool {
    header.is_some_and(|h| h.split(',').map(|t| t.trim().trim_matches('"')).any(|t| t == tag))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edge_key_round_trip_without_padding() {
        let k = EdgeKey {
            server_url: "http://10.0.0.1:9000".into(),
            tunnel_addr: "10.0.0.1:8000".into(),
            fingerprint: "abc+/def=".into(),
            environment_id: 7,
        };
        let enc = k.encode();
        assert!(!enc.ends_with('='));
        let raw = base64::engine::general_purpose::STANDARD_NO_PAD.decode(&enc).unwrap();
        assert_eq!(raw, b"http://10.0.0.1:9000|10.0.0.1:8000|abc+/def=|7");
        assert_eq!(EdgeKey::decode(&enc).unwrap(), k);
        assert_eq!(EdgeKey::decode("bm9waXBlcw"), Err(EdgeError::Key));
    }

    #[test]
    fn credentials_round_trip_and_bind_to_the_edge_id() {
        let s = seal_credentials("user:secret", "edge-1").unwrap();
        assert!(!s.ends_with('='));
        assert_eq!(open_credentials(&s, "edge-1").unwrap(), "user:secret");
        assert_eq!(open_credentials(&s, "edge-2"), Err(EdgeError::Open));
        // Fresh nonce each time.
        assert_ne!(s, seal_credentials("user:secret", "edge-1").unwrap());
    }

    #[test]
    fn credentials_key_is_the_hex_md5_of_the_edge_id() {
        // Independent construction: AES-256-GCM keyed with the ASCII hex digest.
        let key = b"5d41402abc4b2a76b9719d911017c592"; // md5("hello")
        let c = Aes256Gcm::new(&(*key).into());
        let nonce = [7u8; 12];
        let mut raw = nonce.to_vec();
        raw.extend(c.encrypt(&Nonce::from(nonce), b"a:b".as_slice()).unwrap());
        let sealed = base64::engine::general_purpose::STANDARD_NO_PAD.encode(raw);
        assert_eq!(open_credentials(&sealed, "hello").unwrap(), "a:b");
    }

    #[test]
    fn if_none_match_lists() {
        assert!(if_none_match_hits(Some("aa, bb"), "bb"));
        assert!(if_none_match_hits(Some("\"bb\""), "bb"));
        assert!(!if_none_match_hits(Some(""), "bb"));
        assert!(!if_none_match_hits(None, "bb"));
        assert_eq!(etag(b"x"), etag(b"x"));
        assert_ne!(etag(b"x"), etag(b"y"));
    }
}
