//! Password hashing: argon2id for new hashes; bcrypt hashes (imported from the
//! reference product) are verified and flagged for re-hashing.

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};

#[derive(Debug, thiserror::Error)]
pub enum PasswordError {
    #[error("password hashing failed")]
    Hash,
    #[error("password too short (minimum {0} characters)")]
    TooShort(usize),
}

/// Result of a successful verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Verified {
    /// The stored hash uses a legacy scheme and should be replaced with [`hash`].
    pub needs_rehash: bool,
}

/// Checks the password policy.
pub fn check_policy(password: &str, min_len: usize) -> Result<(), PasswordError> {
    if password.chars().count() < min_len {
        return Err(PasswordError::TooShort(min_len));
    }
    Ok(())
}

/// Hashes a password with argon2id (default parameters of the `argon2` crate, which
/// follow the OWASP recommendation).
pub fn hash(password: &str) -> Result<String, PasswordError> {
    let salt = crate::random_bytes::<16>();
    let h: PasswordHash =
        Argon2::default().hash_password_with_salt(password.as_bytes(), &salt).map_err(|_| PasswordError::Hash)?;
    Ok(h.to_string())
}

/// Verifies a password against a stored argon2 or bcrypt hash. `None` on mismatch or
/// unknown format.
pub fn verify(password: &str, stored: &str) -> Option<Verified> {
    if stored.starts_with("$2a$") || stored.starts_with("$2b$") || stored.starts_with("$2y$") {
        return bcrypt::verify(password, stored).ok().filter(|ok| *ok).map(|_| Verified { needs_rehash: true });
    }
    let parsed = PasswordHash::new(stored).ok()?;
    Argon2::default().verify_password(password.as_bytes(), &parsed).ok().map(|_| Verified { needs_rehash: false })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argon2_round_trip() {
        let h = hash("correct horse battery").unwrap();
        assert!(h.starts_with("$argon2id$"));
        assert_eq!(verify("correct horse battery", &h), Some(Verified { needs_rehash: false }));
        assert_eq!(verify("wrong", &h), None);
    }

    #[test]
    fn bcrypt_is_accepted_and_flagged() {
        let h = bcrypt::hash("legacy-pass", 4).unwrap();
        assert_eq!(verify("legacy-pass", &h), Some(Verified { needs_rehash: true }));
        assert_eq!(verify("nope", &h), None);
    }

    #[test]
    fn garbage_hash_never_verifies() {
        assert_eq!(verify("x", "not-a-hash"), None);
        assert_eq!(verify("x", ""), None);
    }

    #[test]
    fn policy() {
        assert!(check_policy("short", 12).is_err());
        assert!(check_policy("long enough pass", 12).is_ok());
    }
}
