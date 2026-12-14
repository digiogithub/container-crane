//! Encryption of secrets at rest (XChaCha20-Poly1305, ADR 0002).
//!
//! Ciphertext layout: `version (1 byte = 1) | nonce (24 bytes) | ciphertext+tag`.

use std::path::Path;

use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};

const VERSION: u8 = 1;
const NONCE_LEN: usize = 24;

#[derive(Debug, thiserror::Error)]
pub enum CryptoError {
    #[error("secret key must be 32 bytes, got {0}")]
    KeyLength(usize),
    #[error("ciphertext is malformed")]
    Malformed,
    #[error("decryption failed (wrong key or corrupted data)")]
    Decrypt,
    #[error("random source failed")]
    Random,
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Encrypts and decrypts secret values with the instance key.
#[derive(Clone)]
pub struct SecretBox {
    cipher: XChaCha20Poly1305,
}

impl std::fmt::Debug for SecretBox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretBox(..)")
    }
}

impl SecretBox {
    pub fn new(key: &[u8]) -> Result<Self, CryptoError> {
        if key.len() != 32 {
            return Err(CryptoError::KeyLength(key.len()));
        }
        let cipher = XChaCha20Poly1305::new_from_slice(key).map_err(|_| CryptoError::KeyLength(key.len()))?;
        Ok(Self { cipher })
    }

    /// Loads the key file, creating it (mode 0600) with a random key when missing.
    pub fn load_or_create(path: &Path) -> Result<Self, CryptoError> {
        match std::fs::read(path) {
            Ok(key) => Self::new(&key),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let mut key = [0u8; 32];
                getrandom::fill(&mut key).map_err(|_| CryptoError::Random)?;
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                write_private(path, &key)?;
                Self::new(&key)
            }
            Err(e) => Err(e.into()),
        }
    }

    pub fn encrypt(&self, plaintext: &[u8]) -> Result<Vec<u8>, CryptoError> {
        let mut nonce = [0u8; NONCE_LEN];
        getrandom::fill(&mut nonce).map_err(|_| CryptoError::Random)?;
        let ct = self.cipher.encrypt(&XNonce::from(nonce), plaintext).map_err(|_| CryptoError::Decrypt)?;
        let mut out = Vec::with_capacity(1 + NONCE_LEN + ct.len());
        out.push(VERSION);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ct);
        Ok(out)
    }

    pub fn decrypt(&self, data: &[u8]) -> Result<Vec<u8>, CryptoError> {
        if data.len() < 1 + NONCE_LEN + 16 || data[0] != VERSION {
            return Err(CryptoError::Malformed);
        }
        let mut nonce = [0u8; NONCE_LEN];
        nonce.copy_from_slice(&data[1..1 + NONCE_LEN]);
        self.cipher.decrypt(&XNonce::from(nonce), &data[1 + NONCE_LEN..]).map_err(|_| CryptoError::Decrypt)
    }
}

/// Magic of a password-sealed blob (backups).
pub const SEALED_MAGIC: &[u8; 8] = b"CRANEBK1";
const SALT_LEN: usize = 16;

fn password_key(password: &str, salt: &[u8]) -> Result<XChaCha20Poly1305, CryptoError> {
    let mut key = [0u8; 32];
    argon2::Argon2::default()
        .hash_password_into(password.as_bytes(), salt, &mut key)
        .map_err(|_| CryptoError::Random)?;
    XChaCha20Poly1305::new_from_slice(&key).map_err(|_| CryptoError::KeyLength(32))
}

/// Seals `data` with a key derived from `password` (Argon2id):
/// `CRANEBK1 | salt (16) | nonce (24) | ciphertext+tag`.
pub fn seal_with_password(password: &str, data: &[u8]) -> Result<Vec<u8>, CryptoError> {
    let mut salt = [0u8; SALT_LEN];
    let mut nonce = [0u8; NONCE_LEN];
    getrandom::fill(&mut salt).map_err(|_| CryptoError::Random)?;
    getrandom::fill(&mut nonce).map_err(|_| CryptoError::Random)?;
    let ct = password_key(password, &salt)?.encrypt(&XNonce::from(nonce), data).map_err(|_| CryptoError::Decrypt)?;
    let mut out = Vec::with_capacity(8 + SALT_LEN + NONCE_LEN + ct.len());
    out.extend_from_slice(SEALED_MAGIC);
    out.extend_from_slice(&salt);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ct);
    Ok(out)
}

/// Opens a blob made by [`seal_with_password`].
pub fn open_with_password(password: &str, data: &[u8]) -> Result<Vec<u8>, CryptoError> {
    let head = 8 + SALT_LEN + NONCE_LEN;
    if data.len() < head + 16 || !data.starts_with(SEALED_MAGIC) {
        return Err(CryptoError::Malformed);
    }
    let salt = &data[8..8 + SALT_LEN];
    let mut nonce = [0u8; NONCE_LEN];
    nonce.copy_from_slice(&data[8 + SALT_LEN..head]);
    password_key(password, salt)?.decrypt(&XNonce::from(nonce), &data[head..]).map_err(|_| CryptoError::Decrypt)
}

#[cfg(unix)]
fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
    f.write_all(data)
}

#[cfg(not(unix))]
fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    std::fs::write(path, data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_tamper_detection() {
        let b = SecretBox::new(&[7u8; 32]).unwrap();
        let ct = b.encrypt(b"registry-password").unwrap();
        assert_eq!(b.decrypt(&ct).unwrap(), b"registry-password");
        let mut bad = ct.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert!(matches!(b.decrypt(&bad), Err(CryptoError::Decrypt)));
        let other = SecretBox::new(&[8u8; 32]).unwrap();
        assert!(other.decrypt(&ct).is_err());
    }

    #[test]
    fn nonces_differ() {
        let b = SecretBox::new(&[1u8; 32]).unwrap();
        assert_ne!(b.encrypt(b"x").unwrap(), b.encrypt(b"x").unwrap());
    }

    #[test]
    fn key_file_created_once() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("secret.key");
        let a = SecretBox::load_or_create(&p).unwrap();
        let ct = a.encrypt(b"s").unwrap();
        let b = SecretBox::load_or_create(&p).unwrap();
        assert_eq!(b.decrypt(&ct).unwrap(), b"s");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn password_seal() {
        let s = seal_with_password("pw", b"archive").unwrap();
        assert!(s.starts_with(SEALED_MAGIC));
        assert_eq!(open_with_password("pw", &s).unwrap(), b"archive");
        assert!(matches!(open_with_password("other", &s), Err(CryptoError::Decrypt)));
        assert!(matches!(open_with_password("pw", b"plain"), Err(CryptoError::Malformed)));
    }

    #[test]
    fn wrong_key_length() {
        assert!(matches!(SecretBox::new(&[0u8; 16]), Err(CryptoError::KeyLength(16))));
    }
}
