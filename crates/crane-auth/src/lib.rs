//! Authentication: local passwords, JWT sessions, API keys, GitHub, Google and generic
//! OIDC/OAuth2 with an email allow-list, and LDAP (ADR 0006).
//!
//! Building blocks without an HTTP server framework or database access: the server wires
//! them to its routes and the store. Only [`oauth`] and [`ldap`] perform network I/O
//! (calls to the identity providers and the directory).

pub mod apikey;
pub mod jwt;
pub mod ldap;
pub mod oauth;
pub mod password;
pub mod ratelimit;
pub mod sso;

/// Fills a buffer with cryptographically secure random bytes.
pub(crate) fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).expect("operating system random source unavailable");
    b
}

/// A random URL-safe token (32 bytes of entropy), e.g. the first-run setup token.
pub fn random_token() -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random_bytes::<32>())
}
