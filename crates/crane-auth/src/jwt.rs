//! Session tokens (JWT, HS256).
//!
//! Claims carry the user's `token_version`; bumping it in the store revokes every
//! outstanding token of that user (logout, password or role change).

use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};

use crane_core::model::{GlobalRole, User, UserId};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claims {
    pub id: UserId,
    pub username: String,
    /// Compatible role code (1 admin, 2 user).
    pub role: i64,
    /// Token version of the user when the token was issued.
    pub tv: i64,
    pub iat: u64,
    pub exp: u64,
}

impl Claims {
    pub fn global_role(&self) -> Option<GlobalRole> {
        GlobalRole::from_compat_code(self.role)
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum JwtError {
    #[error("invalid or expired token")]
    Invalid,
    #[error("signing failed")]
    Sign,
    #[error("invalid signing key")]
    Key,
}

/// Issues and verifies tokens with the instance signing key.
#[derive(Clone)]
pub struct JwtKeys {
    enc: EncodingKey,
    dec: DecodingKey,
    lifetime_secs: u64,
}

impl std::fmt::Debug for JwtKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JwtKeys").field("lifetime_secs", &self.lifetime_secs).finish_non_exhaustive()
    }
}

/// Generates a new random signing key (stored encrypted by the caller).
pub fn generate_key() -> Vec<u8> {
    crate::random_bytes::<64>().to_vec()
}

impl JwtKeys {
    pub fn new(secret: &[u8], lifetime_secs: u64) -> Result<Self, JwtError> {
        Ok(Self {
            enc: EncodingKey::from_secret(secret).map_err(|_| JwtError::Key)?,
            dec: DecodingKey::from_secret(secret).map_err(|_| JwtError::Key)?,
            lifetime_secs,
        })
    }

    pub fn lifetime_secs(&self) -> u64 {
        self.lifetime_secs
    }

    pub fn issue(&self, user: &User, now: u64) -> Result<String, JwtError> {
        self.issue_for(user, now, self.lifetime_secs)
    }

    /// Issues a token with an explicit lifetime (the administrator's session timeout).
    pub fn issue_for(&self, user: &User, now: u64, lifetime_secs: u64) -> Result<String, JwtError> {
        let claims = Claims {
            id: user.id,
            username: user.username.clone(),
            role: user.role.compat_code(),
            tv: user.token_version,
            iat: now,
            exp: now + lifetime_secs,
        };
        jsonwebtoken::encode(&Header::new(Algorithm::HS256), &claims, &self.enc).map_err(|_| JwtError::Sign)
    }

    /// Verifies signature and expiry against `now` (seconds since the epoch).
    pub fn verify(&self, token: &str, now: u64) -> Result<Claims, JwtError> {
        let mut v = Validation::new(Algorithm::HS256);
        // Expiry is checked below against the caller's clock, which keeps tests deterministic.
        v.validate_exp = false;
        v.required_spec_claims.clear();
        let data = jsonwebtoken::decode::<Claims>(token, &self.dec, &v).map_err(|_| JwtError::Invalid)?;
        if data.claims.exp <= now {
            return Err(JwtError::Invalid);
        }
        Ok(data.claims)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user() -> User {
        User { id: 7, username: "ana".into(), role: GlobalRole::User, token_version: 3 }
    }

    #[test]
    fn issue_and_verify() {
        let k = JwtKeys::new(b"0123456789abcdef0123456789abcdef", 3600).unwrap();
        let t = k.issue(&user(), 1_000).unwrap();
        let c = k.verify(&t, 1_100).unwrap();
        assert_eq!((c.id, c.tv, c.exp), (7, 3, 4_600));
        assert_eq!(c.global_role(), Some(GlobalRole::User));
    }

    #[test]
    fn expired_and_foreign_tokens_fail() {
        let k = JwtKeys::new(b"0123456789abcdef0123456789abcdef", 10).unwrap();
        let t = k.issue(&user(), 1_000).unwrap();
        assert_eq!(k.verify(&t, 1_010), Err(JwtError::Invalid));
        let other = JwtKeys::new(b"another-key-another-key-another!", 10).unwrap();
        assert_eq!(other.verify(&t, 1_001), Err(JwtError::Invalid));
        assert_eq!(k.verify("garbage", 1_001), Err(JwtError::Invalid));
    }
}
