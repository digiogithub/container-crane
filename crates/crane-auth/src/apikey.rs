//! API keys (`X-API-Key`).
//!
//! Keys are shown once and stored as `base64(SHA-256(key))`, the same digest form the
//! reference product uses, so imported keys keep working (ADR 0006/0009).

use base64::Engine;
use sha2::{Digest, Sha256};

/// Prefix of keys issued by container-crane.
pub const PREFIX: &str = "ccr_";

/// A freshly generated key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedKey {
    /// The full key, returned to the user once.
    pub raw: String,
    /// First characters, stored for display.
    pub prefix: String,
    /// Stored digest.
    pub digest: String,
}

pub fn generate() -> GeneratedKey {
    let raw = format!("{PREFIX}{}", base64::engine::general_purpose::STANDARD.encode(crate::random_bytes::<32>()));
    GeneratedKey { prefix: raw.chars().take(7).collect(), digest: digest(&raw), raw }
}

/// Digest under which a key is stored and looked up.
pub fn digest(raw: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(Sha256::digest(raw.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_keys_are_unique_and_digest_matches() {
        let a = generate();
        let b = generate();
        assert_ne!(a.raw, b.raw);
        assert!(a.raw.starts_with(PREFIX));
        assert_eq!(a.prefix.len(), 7);
        assert_eq!(digest(&a.raw), a.digest);
        assert_ne!(a.digest, b.digest);
    }

    #[test]
    fn digest_is_base64_sha256() {
        // SHA-256("abc") = ba7816bf...
        assert_eq!(digest("abc"), "ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=");
    }
}
