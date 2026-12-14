//! Minimal SSH-2 server, just what the edge agent's tunnel client (chisel 1.10, Go
//! `x/crypto/ssh`) needs (ADR 0010):
//!
//! - key exchange `curve25519-sha256` (and its `@libssh.org` alias), host key
//!   `ssh-ed25519`, ciphers `aes128-gcm@openssh.com` / `aes256-gcm@openssh.com` (AEAD,
//!   so no MAC is used), no compression, strict key exchange (`kex-strict-s-v00`),
//!   re-keying when the client asks;
//! - password authentication only;
//! - the global request `config` (the client's JSON remotes; answered by the caller)
//!   and `ping`;
//! - channels the **server** opens, of type `chisel`, whose extra data is the raw
//!   `host:port` the client dials, with window flow control both ways.
//!
//! Anything else is refused. Transport framing follows RFC 4253 and RFC 5647 (as
//! amended by OpenSSH for the `@openssh.com` GCM names: the packet length is sent in
//! clear and authenticated as associated data).

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes128Gcm, Aes256Gcm, KeyInit, Nonce};
use axum::body::Bytes;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{Semaphore, mpsc, oneshot};

const MSG_DISCONNECT: u8 = 1;
const MSG_IGNORE: u8 = 2;
const MSG_UNIMPLEMENTED: u8 = 3;
const MSG_DEBUG: u8 = 4;
const MSG_SERVICE_REQUEST: u8 = 5;
const MSG_SERVICE_ACCEPT: u8 = 6;
const MSG_KEXINIT: u8 = 20;
const MSG_NEWKEYS: u8 = 21;
const MSG_KEX_ECDH_INIT: u8 = 30;
const MSG_KEX_ECDH_REPLY: u8 = 31;
const MSG_USERAUTH_REQUEST: u8 = 50;
const MSG_USERAUTH_FAILURE: u8 = 51;
const MSG_USERAUTH_SUCCESS: u8 = 52;
const MSG_GLOBAL_REQUEST: u8 = 80;
const MSG_REQUEST_SUCCESS: u8 = 81;
const MSG_REQUEST_FAILURE: u8 = 82;
const MSG_CHANNEL_OPEN: u8 = 90;
const MSG_CHANNEL_OPEN_CONFIRMATION: u8 = 91;
const MSG_CHANNEL_OPEN_FAILURE: u8 = 92;
const MSG_CHANNEL_WINDOW_ADJUST: u8 = 93;
const MSG_CHANNEL_DATA: u8 = 94;
const MSG_CHANNEL_EXTENDED_DATA: u8 = 95;
const MSG_CHANNEL_EOF: u8 = 96;
const MSG_CHANNEL_CLOSE: u8 = 97;
const MSG_CHANNEL_REQUEST: u8 = 98;
const MSG_CHANNEL_FAILURE: u8 = 100;

const SERVER_ID: &str = "SSH-2.0-crane_tunnel";
const KEX_ALGS: [&str; 2] = ["curve25519-sha256", "curve25519-sha256@libssh.org"];
const STRICT_CLIENT: &str = "kex-strict-c-v00@openssh.com";
const STRICT_SERVER: &str = "kex-strict-s-v00@openssh.com";
const HOST_KEY_ALG: &str = "ssh-ed25519";
const CIPHERS: [&str; 2] = ["aes128-gcm@openssh.com", "aes256-gcm@openssh.com"];
/// Largest packet we accept (RFC 4253 asks for 35000 bytes; our channels take 32 KiB
/// of data per packet).
pub(crate) const MAX_PACKET: usize = 64 * 1024;
/// Window we grant the client on each channel, and the largest data packet we accept.
const LOCAL_WINDOW: u32 = 2 * 1024 * 1024;
const LOCAL_MAX_PACKET: u32 = 32 * 1024;
const AUTH_ATTEMPTS: u32 = 3;
/// A peer that does not take our output for this long is dropped.
const WRITE_TIMEOUT: Duration = Duration::from_secs(30);
/// Output held back during a key exchange, at most (messages, bytes).
const MAX_HELD: (usize, usize) = (4096, 4 * 1024 * 1024);
/// Decrypted packets read ahead of the session loop.
const READ_AHEAD: usize = 4;

/// An attacker-supplied string fit for a log line: at most `max` characters, control
/// and non-ASCII characters escaped.
pub(crate) fn printable(s: &str, max: usize) -> String {
    s.chars().take(max).flat_map(char::escape_default).collect()
}

async fn with_write_timeout<T>(f: impl std::future::Future<Output = std::io::Result<T>>) -> Result<T, SshError> {
    match tokio::time::timeout(WRITE_TIMEOUT, f).await {
        Ok(r) => Ok(r?),
        Err(_) => Err(SshError::Io(std::io::ErrorKind::TimedOut.into())),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SshError {
    #[error("protocol error: {0}")]
    Protocol(String),
    #[error("i/o: {0}")]
    Io(#[from] std::io::Error),
    #[error("connection closed")]
    Closed,
}

fn proto(m: impl Into<String>) -> SshError {
    SshError::Protocol(m.into())
}

// ---------------------------------------------------------------- wire encoding

pub(crate) fn put_u32(b: &mut Vec<u8>, v: u32) {
    b.extend_from_slice(&v.to_be_bytes());
}

pub(crate) fn put_str(b: &mut Vec<u8>, s: &[u8]) {
    put_u32(b, s.len() as u32);
    b.extend_from_slice(s);
}

/// Unsigned big-endian integer as an SSH `mpint`.
pub(crate) fn put_mpint(b: &mut Vec<u8>, x: &[u8]) {
    let x = &x[x.iter().take_while(|v| **v == 0).count()..];
    if x.first().is_some_and(|v| v & 0x80 != 0) {
        put_u32(b, x.len() as u32 + 1);
        b.push(0);
        b.extend_from_slice(x);
    } else {
        put_str(b, x);
    }
}

pub(crate) struct Rd<'a>(pub &'a [u8]);

impl<'a> Rd<'a> {
    pub fn u8(&mut self) -> Result<u8, SshError> {
        let (v, rest) = self.0.split_first().ok_or_else(|| proto("short message"))?;
        self.0 = rest;
        Ok(*v)
    }
    pub fn u32(&mut self) -> Result<u32, SshError> {
        if self.0.len() < 4 {
            return Err(proto("short message"));
        }
        let (v, rest) = self.0.split_at(4);
        self.0 = rest;
        Ok(u32::from_be_bytes([v[0], v[1], v[2], v[3]]))
    }
    pub fn bool(&mut self) -> Result<bool, SshError> {
        Ok(self.u8()? != 0)
    }
    pub fn bytes(&mut self) -> Result<&'a [u8], SshError> {
        let n = self.u32()? as usize;
        if self.0.len() < n {
            return Err(proto("short message"));
        }
        let (v, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(v)
    }
    pub fn str(&mut self) -> Result<&'a str, SshError> {
        std::str::from_utf8(self.bytes()?).map_err(|_| proto("invalid UTF-8"))
    }
    pub fn names(&mut self) -> Result<Vec<&'a str>, SshError> {
        Ok(self.str()?.split(',').filter(|s| !s.is_empty()).collect())
    }
    pub fn rest(&mut self) -> &'a [u8] {
        std::mem::take(&mut self.0)
    }
}

// ---------------------------------------------------------------- host key

/// The tunnel server's Ed25519 host key.
pub struct HostKey(ed25519_dalek::SigningKey);

impl std::fmt::Debug for HostKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostKey").field("fingerprint", &self.fingerprint()).finish()
    }
}

impl HostKey {
    pub fn from_seed(seed: [u8; 32]) -> Self {
        Self(ed25519_dalek::SigningKey::from_bytes(&seed))
    }

    pub fn seed(&self) -> [u8; 32] {
        self.0.to_bytes()
    }

    /// Public key in SSH wire format (`string "ssh-ed25519" || string key`).
    pub fn public_blob(&self) -> Vec<u8> {
        let mut b = Vec::new();
        put_str(&mut b, HOST_KEY_ALG.as_bytes());
        put_str(&mut b, self.0.verifying_key().as_bytes());
        b
    }

    /// What the tunnel client pins: base64 (standard, padded) of the SHA-256 of the
    /// public key blob.
    pub fn fingerprint(&self) -> String {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD.encode(Sha256::digest(self.public_blob()))
    }

    fn sign_blob(&self, data: &[u8]) -> Vec<u8> {
        use ed25519_dalek::Signer as _;
        let sig = self.0.sign(data);
        let mut b = Vec::new();
        put_str(&mut b, HOST_KEY_ALG.as_bytes());
        put_str(&mut b, &sig.to_bytes());
        b
    }
}

// ---------------------------------------------------------------- packet layer

enum Aead2 {
    A128(Box<Aes128Gcm>),
    A256(Box<Aes256Gcm>),
}

/// One direction's AEAD state: cipher and the 12-byte nonce whose last 8 bytes count
/// packets.
pub(crate) struct Keys {
    aead: Aead2,
    iv: [u8; 12],
}

impl Keys {
    pub(crate) fn new(cipher: &str, key: &[u8], iv: &[u8]) -> Result<Self, SshError> {
        let aead = match cipher {
            "aes128-gcm@openssh.com" => {
                Aead2::A128(Box::new(Aes128Gcm::new_from_slice(&key[..16]).map_err(|_| proto("key length"))?))
            }
            "aes256-gcm@openssh.com" => {
                Aead2::A256(Box::new(Aes256Gcm::new_from_slice(&key[..32]).map_err(|_| proto("key length"))?))
            }
            _ => return Err(proto("unsupported cipher")),
        };
        let iv: [u8; 12] = iv[..12].try_into().map_err(|_| proto("iv length"))?;
        Ok(Self { aead, iv })
    }

    fn next_nonce(&mut self) -> [u8; 12] {
        let n = self.iv;
        let mut ctr = [0u8; 8];
        ctr.copy_from_slice(&self.iv[4..]);
        self.iv[4..].copy_from_slice(&u64::from_be_bytes(ctr).wrapping_add(1).to_be_bytes());
        n
    }

    fn seal(&mut self, aad: &[u8], plain: &[u8]) -> Result<Vec<u8>, SshError> {
        let n = Nonce::from(self.next_nonce());
        let p = Payload { msg: plain, aad };
        match &self.aead {
            Aead2::A128(c) => c.encrypt(&n, p),
            Aead2::A256(c) => c.encrypt(&n, p),
        }
        .map_err(|_| proto("encryption failed"))
    }

    fn open(&mut self, aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>, SshError> {
        let n = Nonce::from(self.next_nonce());
        let p = Payload { msg: sealed, aad };
        match &self.aead {
            Aead2::A128(c) => c.decrypt(&n, p),
            Aead2::A256(c) => c.decrypt(&n, p),
        }
        .map_err(|_| proto("message authentication failed"))
    }
}

pub(crate) struct PacketReader<R> {
    r: R,
    keys: Option<Keys>,
    seq: u32,
}

impl<R: AsyncRead + Unpin> PacketReader<R> {
    pub fn new(r: R) -> Self {
        Self { r, keys: None, seq: 0 }
    }

    /// Identification line of the peer (`SSH-...`), without CR LF; earlier lines are
    /// skipped as RFC 4253 allows.
    pub async fn read_ident(&mut self) -> Result<String, SshError> {
        for _ in 0..16 {
            let mut line = Vec::new();
            loop {
                let b = self.r.read_u8().await?;
                if b == b'\n' {
                    break;
                }
                if line.len() > 255 {
                    return Err(proto("identification line too long"));
                }
                line.push(b);
            }
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if line.starts_with(b"SSH-") {
                return String::from_utf8(line).map_err(|_| proto("invalid identification"));
            }
        }
        Err(proto("no identification line"))
    }

    pub fn set_keys(&mut self, k: Keys) {
        self.keys = Some(k);
    }

    pub async fn read(&mut self) -> Result<Vec<u8>, SshError> {
        let mut len = [0u8; 4];
        self.r.read_exact(&mut len).await.map_err(|e| match e.kind() {
            std::io::ErrorKind::UnexpectedEof => SshError::Closed,
            _ => SshError::Io(e),
        })?;
        let n = u32::from_be_bytes(len) as usize;
        if !(5..=MAX_PACKET).contains(&n) {
            return Err(proto("bad packet length"));
        }
        let body = match &mut self.keys {
            None => {
                let mut b = vec![0u8; n];
                self.r.read_exact(&mut b).await?;
                b
            }
            Some(k) => {
                if !n.is_multiple_of(16) {
                    return Err(proto("bad packet length"));
                }
                let mut b = vec![0u8; n + 16];
                self.r.read_exact(&mut b).await?;
                k.open(&len, &b)?
            }
        };
        self.seq = self.seq.wrapping_add(1);
        let pad = body[0] as usize;
        if pad < 4 || pad + 1 >= body.len() {
            return Err(proto("bad padding"));
        }
        Ok(body[1..body.len() - pad].to_vec())
    }
}

pub(crate) struct PacketWriter<W> {
    w: W,
    keys: Option<Keys>,
    seq: u32,
}

impl<W: AsyncWrite + Unpin> PacketWriter<W> {
    pub fn new(w: W) -> Self {
        Self { w, keys: None, seq: 0 }
    }

    pub fn set_keys(&mut self, k: Keys) {
        self.keys = Some(k);
    }

    pub async fn write_raw(&mut self, b: &[u8]) -> Result<(), SshError> {
        let w = &mut self.w;
        with_write_timeout(async move {
            w.write_all(b).await?;
            w.flush().await
        })
        .await
    }

    pub async fn write(&mut self, payload: &[u8]) -> Result<(), SshError> {
        let (block, len_in_block) = if self.keys.is_some() { (16, 0) } else { (8, 4) };
        let mut pad = block - (len_in_block + 1 + payload.len()) % block;
        if pad < 4 {
            pad += block;
        }
        let mut body = Vec::with_capacity(1 + payload.len() + pad);
        body.push(pad as u8);
        body.extend_from_slice(payload);
        let mut padding = vec![0u8; pad];
        getrandom::fill(&mut padding).map_err(|_| proto("no randomness"))?;
        body.extend_from_slice(&padding);
        let len = (body.len() as u32).to_be_bytes();
        let mut out = Vec::with_capacity(4 + body.len() + 16);
        out.extend_from_slice(&len);
        match &mut self.keys {
            None => out.extend_from_slice(&body),
            Some(k) => out.extend_from_slice(&k.seal(&len, &body)?),
        }
        self.seq = self.seq.wrapping_add(1);
        self.write_raw(&out).await
    }
}

// ---------------------------------------------------------------- key exchange

#[cfg(test)]
pub(crate) const KEX_ECDH_INIT: u8 = MSG_KEX_ECDH_INIT;

pub(crate) fn kexinit(kex: &[&str], host_key: &str) -> Vec<u8> {
    let mut b = vec![MSG_KEXINIT];
    let mut cookie = [0u8; 16];
    let _ = getrandom::fill(&mut cookie);
    b.extend_from_slice(&cookie);
    let ciphers = CIPHERS.join(",");
    for list in [kex.join(","), host_key.to_owned(), ciphers.clone(), ciphers] {
        put_str(&mut b, list.as_bytes());
    }
    // MACs are not used with AEAD ciphers, but the lists must not be empty.
    for list in ["hmac-sha2-256", "hmac-sha2-256", "none", "none", "", ""] {
        put_str(&mut b, list.as_bytes());
    }
    b.push(0);
    put_u32(&mut b, 0);
    b
}

/// Algorithms both sides agreed on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Agreed {
    pub cipher_in: String,
    pub cipher_out: String,
    /// The peer asked for strict key exchange (and we offer it).
    pub strict: bool,
}

/// Picks, for each list, the first client algorithm the server supports.
pub(crate) fn agree(client_kexinit: &[u8]) -> Result<Agreed, SshError> {
    let mut r = Rd(client_kexinit);
    if r.u8()? != MSG_KEXINIT {
        return Err(proto("expected KEXINIT"));
    }
    if r.0.len() < 16 {
        return Err(proto("short KEXINIT"));
    }
    r.0 = &r.0[16..];
    let kex = r.names()?;
    let host = r.names()?;
    let c2s = r.names()?;
    let s2c = r.names()?;
    let pick = |client: &[&str], server: &[&str], what: &str| {
        client
            .iter()
            .find(|c| server.contains(c))
            .map(|c| (*c).to_owned())
            .ok_or_else(|| proto(format!("no common {what} algorithm")))
    };
    pick(&kex, &KEX_ALGS, "key exchange")?;
    pick(&host, &[HOST_KEY_ALG], "host key")?;
    Ok(Agreed {
        cipher_in: pick(&c2s, &CIPHERS, "cipher")?,
        cipher_out: pick(&s2c, &CIPHERS, "cipher")?,
        strict: kex.contains(&STRICT_CLIENT),
    })
}

/// Exchange hash of `curve25519-sha256`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn exchange_hash(
    v_c: &[u8],
    v_s: &[u8],
    i_c: &[u8],
    i_s: &[u8],
    k_s: &[u8],
    q_c: &[u8],
    q_s: &[u8],
    k: &[u8],
) -> [u8; 32] {
    let mut b = Vec::new();
    for s in [v_c, v_s, i_c, i_s, k_s, q_c, q_s] {
        put_str(&mut b, s);
    }
    put_mpint(&mut b, k);
    Sha256::digest(&b).into()
}

/// RFC 4253 7.2 key derivation (SHA-256), `len` bytes for `letter`.
pub(crate) fn derive(k: &[u8], h: &[u8], letter: u8, session_id: &[u8], len: usize) -> Vec<u8> {
    let mut kenc = Vec::new();
    put_mpint(&mut kenc, k);
    let mut out = Sha256::new().chain_update(&kenc).chain_update(h).chain_update([letter]).chain_update(session_id);
    let mut key = out.finalize_reset().to_vec();
    while key.len() < len {
        out.update(&kenc);
        out.update(h);
        out.update(&key);
        key.extend_from_slice(&out.finalize_reset());
    }
    key.truncate(len);
    key
}

fn key_len(cipher: &str) -> usize {
    if cipher.starts_with("aes256") { 32 } else { 16 }
}

/// Server side of one `curve25519-sha256` exchange: the reply to send and the keys for
/// each direction.
fn server_kex(
    idents: (&[u8], &[u8]),
    kexinits: (&[u8], &[u8]),
    host: &HostKey,
    ecdh_init: &[u8],
    session_id: Option<&[u8]>,
) -> Result<(Vec<u8>, [u8; 32], Keys, Keys), SshError> {
    let agreed = agree(kexinits.0)?;
    let mut r = Rd(ecdh_init);
    r.u8()?;
    let q_c: [u8; 32] = r.bytes()?.try_into().map_err(|_| proto("bad ECDH public key"))?;
    let mut secret = [0u8; 32];
    getrandom::fill(&mut secret).map_err(|_| proto("no randomness"))?;
    let q_s = x25519_dalek::x25519(secret, x25519_dalek::X25519_BASEPOINT_BYTES);
    let k = x25519_dalek::x25519(secret, q_c);
    if k.iter().all(|b| *b == 0) {
        return Err(proto("weak ECDH key"));
    }
    let k_s = host.public_blob();
    let h = exchange_hash(idents.0, idents.1, kexinits.0, kexinits.1, &k_s, &q_c, &q_s, &k);
    let sid = session_id.unwrap_or(&h);
    let keys_in = Keys::new(
        &agreed.cipher_in,
        &derive(&k, &h, b'C', sid, key_len(&agreed.cipher_in)),
        &derive(&k, &h, b'A', sid, 12),
    )?;
    let keys_out = Keys::new(
        &agreed.cipher_out,
        &derive(&k, &h, b'D', sid, key_len(&agreed.cipher_out)),
        &derive(&k, &h, b'B', sid, 12),
    )?;
    let mut reply = vec![MSG_KEX_ECDH_REPLY];
    put_str(&mut reply, &k_s);
    put_str(&mut reply, &q_s);
    put_str(&mut reply, &host.sign_blob(&h));
    Ok((reply, h, keys_in, keys_out))
}

// ---------------------------------------------------------------- session

/// One reverse remote of the client's `config` request.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Remote {
    #[serde(default)]
    pub local_host: String,
    #[serde(default)]
    pub local_port: String,
    #[serde(default)]
    pub remote_host: String,
    #[serde(default)]
    pub remote_port: String,
    #[serde(default)]
    pub reverse: bool,
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ClientConfig {
    #[serde(default)]
    remotes: Option<Vec<Remote>>,
}

/// Decisions the session leaves to its owner.
pub trait Hooks: Send + Sync + 'static {
    /// The environment these credentials open a tunnel for.
    fn authenticate(&self, user: &str, password: &str) -> Option<i64>;
    /// Accepts the client's remotes, returning the `host:port` channels are opened to.
    fn configure(&self, env: i64, remotes: &[Remote]) -> Result<String, String>;
    /// The tunnel is usable; false refuses it (another one is open), ending the session.
    fn ready(&self, env: i64, handle: SessionHandle) -> bool;
    /// The tunnel is gone.
    fn closed(&self, env: i64, session: u64);
}

/// What a channel delivers to its user.
#[derive(Debug)]
pub enum ChanEvent {
    Data(Bytes),
    Eof,
}

/// A channel the server opened, from the opener's side.
#[derive(Debug)]
pub struct OpenedChannel {
    pub id: u32,
    pub events: mpsc::UnboundedReceiver<ChanEvent>,
    /// Bytes the client still accepts (acquire before sending data).
    pub window: Arc<Semaphore>,
    pub max_packet: u32,
}

#[derive(Debug)]
pub(crate) enum Cmd {
    Open { target: String, reply: oneshot::Sender<Result<OpenedChannel, String>> },
    Data { id: u32, data: Bytes },
    Eof { id: u32 },
    Close { id: u32 },
    Consumed { id: u32, n: u32 },
    Disconnect,
}

static SESSION_IDS: AtomicU64 = AtomicU64::new(1);

/// Handle to a running, authenticated session.
#[derive(Debug, Clone)]
pub struct SessionHandle {
    pub id: u64,
    tx: mpsc::Sender<Cmd>,
}

impl SessionHandle {
    /// Opens a `chisel` channel to `target` (`host:port` on the client's side).
    pub async fn open(&self, target: &str) -> Result<OpenedChannel, String> {
        let (reply, rx) = oneshot::channel();
        self.tx.send(Cmd::Open { target: target.to_owned(), reply }).await.map_err(|_| "tunnel closed".to_owned())?;
        tokio::time::timeout(Duration::from_secs(30), rx)
            .await
            .map_err(|_| "the agent did not open the channel".to_owned())?
            .map_err(|_| "tunnel closed".to_owned())?
    }
    pub async fn send(&self, id: u32, data: Bytes) -> bool {
        self.tx.send(Cmd::Data { id, data }).await.is_ok()
    }
    pub async fn eof(&self, id: u32) {
        let _ = self.tx.send(Cmd::Eof { id }).await;
    }
    pub async fn close(&self, id: u32) {
        let _ = self.tx.send(Cmd::Close { id }).await;
    }
    pub async fn consumed(&self, id: u32, n: u32) {
        let _ = self.tx.send(Cmd::Consumed { id, n }).await;
    }
    pub async fn disconnect(&self) {
        let _ = self.tx.send(Cmd::Disconnect).await;
    }
    /// Asks the session to end without waiting (from synchronous code).
    pub fn disconnect_now(&self) {
        let tx = self.tx.clone();
        if tx.try_send(Cmd::Disconnect).is_err() {
            tokio::spawn(async move {
                let _ = tx.send(Cmd::Disconnect).await;
            });
        }
    }

    pub fn is_closed(&self) -> bool {
        self.tx.is_closed()
    }

    #[cfg(test)]
    pub(crate) fn for_test(id: u64) -> (Self, mpsc::Receiver<Cmd>) {
        let (tx, rx) = mpsc::channel(4);
        (Self { id, tx }, rx)
    }
}

type OpenReply = oneshot::Sender<Result<OpenedChannel, String>>;

struct Chan {
    remote_id: Option<u32>,
    /// Bytes the client may still send us on this channel.
    recv_window: u32,
    events: mpsc::UnboundedSender<ChanEvent>,
    window: Arc<Semaphore>,
    pending: Option<(OpenReply, mpsc::UnboundedReceiver<ChanEvent>)>,
    consumed: u32,
    sent_close: bool,
    close_wanted: bool,
}

/// Where a key exchange stands (the client always starts it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KexState {
    /// No exchange running (or ours was sent and the client's KEXINIT is awaited).
    Idle,
    /// The client's KEXINIT arrived; its ECDH init is next.
    GotInit,
    /// We replied and sent NEWKEYS; the client's NEWKEYS is next.
    SentReply,
}

#[derive(PartialEq, Eq)]
enum Phase {
    Kex,
    Auth,
    Config,
    Open,
}

/// Tells the owner an open tunnel is gone when the session ends, however it ends
/// (an error, the peer, or a panic unwinding through the session).
struct OpenGuard {
    hooks: Arc<dyn Hooks>,
    env: i64,
    id: u64,
}

impl Drop for OpenGuard {
    fn drop(&mut self) {
        self.hooks.closed(self.env, self.id);
    }
}

struct Session<W> {
    out: PacketWriter<W>,
    keys_in_tx: mpsc::Sender<Keys>,
    host: Arc<HostKey>,
    hooks: Arc<dyn Hooks>,
    v_c: Vec<u8>,
    i_s: Vec<u8>,
    i_c: Vec<u8>,
    session_id: Option<Vec<u8>>,
    /// Our KEXINIT went out and NEWKEYS not yet: hold other messages.
    kex_running: bool,
    kex: KexState,
    strict: bool,
    held: VecDeque<Vec<u8>>,
    held_bytes: usize,
    phase: Phase,
    auth_failures: u32,
    env: Option<i64>,
    target: String,
    handle: Option<SessionHandle>,
    chans: HashMap<u32, Chan>,
    next_chan: u32,
    id: u64,
    open_guard: Option<OpenGuard>,
}

/// Runs one session over an established byte stream until it ends. Everything before
/// the tunnel is open (identification, key exchange, authentication, configuration)
/// must finish within `handshake`.
pub async fn serve<R, W>(
    read: R,
    write: W,
    host: Arc<HostKey>,
    hooks: Arc<dyn Hooks>,
    handshake: Duration,
) -> Result<(), SshError>
where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let deadline = tokio::time::Instant::now() + handshake;
    let timeout = || proto("handshake timeout");
    let mut out = PacketWriter::new(write);
    let mut input = PacketReader::new(read);
    let mut kex = KEX_ALGS.to_vec();
    kex.push(STRICT_SERVER);
    let i_s = kexinit(&kex, HOST_KEY_ALG);
    let v_c = tokio::time::timeout_at(deadline, async {
        out.write_raw(format!("{SERVER_ID}\r\n").as_bytes()).await?;
        let v_c = input.read_ident().await?;
        out.write(&i_s).await?;
        Ok::<_, SshError>(v_c)
    })
    .await
    .map_err(|_| timeout())??;
    // Reader task: decrypts packets and switches keys right after each NEWKEYS.
    let (pkt_tx, mut pkt_rx) = mpsc::channel::<Result<Vec<u8>, SshError>>(READ_AHEAD);
    // One key exchange at a time: at most one set of keys is ever pending.
    let (keys_in_tx, mut keys_in_rx) = mpsc::channel::<Keys>(1);
    let reader = tokio::spawn(async move {
        loop {
            let p = input.read().await;
            let newkeys = matches!(&p, Ok(b) if b.first() == Some(&MSG_NEWKEYS));
            let stop = p.is_err();
            if pkt_tx.send(p).await.is_err() || stop {
                break;
            }
            if newkeys {
                match keys_in_rx.recv().await {
                    Some(k) => {
                        input.set_keys(k);
                        input.seq = 0;
                    }
                    None => break,
                }
            }
        }
    });
    let (cmd_tx, mut cmd_rx) = mpsc::channel::<Cmd>(64);
    let id = SESSION_IDS.fetch_add(1, Ordering::Relaxed);
    let mut s = Session {
        out,
        keys_in_tx,
        host,
        hooks,
        v_c: v_c.into_bytes(),
        i_s,
        i_c: vec![],
        session_id: None,
        kex_running: true,
        kex: KexState::Idle,
        strict: false,
        held: VecDeque::new(),
        held_bytes: 0,
        phase: Phase::Kex,
        auth_failures: 0,
        env: None,
        target: String::new(),
        handle: Some(SessionHandle { id, tx: cmd_tx }),
        chans: HashMap::new(),
        next_chan: 0,
        id,
        open_guard: None,
    };
    let result = loop {
        let ready = s.phase == Phase::Open;
        tokio::select! {
            p = pkt_rx.recv() => match p {
                Some(Ok(p)) => {
                    let r = if ready {
                        s.packet(&p).await
                    } else {
                        tokio::time::timeout_at(deadline, s.packet(&p)).await.unwrap_or_else(|_| Err(timeout()))
                    };
                    if let Err(e) = r { break Err(e) }
                }
                Some(Err(e)) => break Err(e),
                None => break Err(SshError::Closed),
            },
            // No commands while a key exchange runs: their senders wait (backpressure)
            // instead of filling the held queue.
            c = cmd_rx.recv(), if ready && !s.kex_running => match c {
                Some(Cmd::Disconnect) | None => {
                    let _ = s.disconnect(11, "idle").await;
                    break Ok(());
                }
                Some(c) => if let Err(e) = s.command(c).await { break Err(e) },
            },
            _ = tokio::time::sleep_until(deadline), if !ready => break Err(timeout()),
        }
    };
    reader.abort();
    // Dropping the session's open guard reports the tunnel closed.
    drop(s);
    match result {
        Err(SshError::Closed) => Ok(()),
        r => r,
    }
}

impl<W: AsyncWrite + Unpin> Session<W> {
    async fn send(&mut self, payload: Vec<u8>) -> Result<(), SshError> {
        let kex_msg =
            matches!(payload.first(), Some(&(MSG_KEXINIT | MSG_NEWKEYS | MSG_KEX_ECDH_REPLY | MSG_DISCONNECT)));
        if self.kex_running && !kex_msg {
            self.held_bytes += payload.len();
            self.held.push_back(payload);
            if self.held.len() > MAX_HELD.0 || self.held_bytes > MAX_HELD.1 {
                return Err(proto("too much output held during key exchange"));
            }
            return Ok(());
        }
        self.out.write(&payload).await
    }

    async fn disconnect(&mut self, reason: u32, why: &str) -> Result<(), SshError> {
        let mut b = vec![MSG_DISCONNECT];
        put_u32(&mut b, reason);
        put_str(&mut b, why.as_bytes());
        put_str(&mut b, b"");
        self.out.write(&b).await
    }

    async fn packet(&mut self, p: &[u8]) -> Result<(), SshError> {
        let msg = *p.first().ok_or_else(|| proto("empty message"))?;
        let initial_kex = self.phase == Phase::Kex;
        // While a key exchange runs, the client sends nothing but its messages.
        if (initial_kex || self.kex != KexState::Idle)
            && !matches!(msg, MSG_KEXINIT | MSG_KEX_ECDH_INIT | MSG_NEWKEYS | MSG_DISCONNECT)
            && (initial_kex || !matches!(msg, MSG_IGNORE | MSG_DEBUG))
        {
            return Err(proto("unexpected message during key exchange"));
        }
        // Connection-layer messages only once authenticated.
        if (MSG_GLOBAL_REQUEST..=127).contains(&msg) && !matches!(self.phase, Phase::Config | Phase::Open) {
            return Err(proto("message before authentication"));
        }
        match msg {
            MSG_KEXINIT => {
                if self.kex != KexState::Idle {
                    return Err(proto("unexpected KEXINIT"));
                }
                self.kex = KexState::GotInit;
                if initial_kex {
                    self.strict = agree(p)?.strict;
                } else {
                    // Re-key asked by the client: answer with our own KEXINIT.
                    let mut kex = KEX_ALGS.to_vec();
                    kex.push(STRICT_SERVER);
                    self.i_s = kexinit(&kex, HOST_KEY_ALG);
                    self.kex_running = true;
                    let i_s = self.i_s.clone();
                    self.out.write(&i_s).await?;
                }
                self.i_c = p.to_vec();
                Ok(())
            }
            MSG_KEX_ECDH_INIT => {
                if self.kex != KexState::GotInit {
                    return Err(proto("unexpected ECDH init"));
                }
                self.kex = KexState::SentReply;
                let (reply, h, keys_in, keys_out) = server_kex(
                    (&self.v_c, SERVER_ID.as_bytes()),
                    (&self.i_c, &self.i_s),
                    &self.host,
                    p,
                    self.session_id.as_deref(),
                )?;
                self.out.write(&reply).await?;
                self.out.write(&[MSG_NEWKEYS]).await?;
                self.out.set_keys(keys_out);
                if self.strict {
                    self.out.seq = 0;
                }
                if self.session_id.is_none() {
                    self.session_id = Some(h.to_vec());
                }
                self.keys_in_tx.try_send(keys_in).map_err(|_| proto("key exchange out of order"))?;
                self.i_c.clear();
                self.kex_running = false;
                while let Some(m) = self.held.pop_front() {
                    self.out.write(&m).await?;
                }
                Ok(())
            }
            MSG_NEWKEYS => {
                if self.kex != KexState::SentReply {
                    return Err(proto("unexpected NEWKEYS"));
                }
                self.kex = KexState::Idle;
                if self.phase == Phase::Kex {
                    self.phase = Phase::Auth;
                }
                Ok(())
            }
            MSG_IGNORE | MSG_DEBUG | MSG_UNIMPLEMENTED => Ok(()),
            MSG_DISCONNECT => Err(SshError::Closed),
            MSG_SERVICE_REQUEST => {
                let name = Rd(&p[1..]).str()?.to_owned();
                if name != "ssh-userauth" || self.phase != Phase::Auth {
                    self.disconnect(7, "service not available").await?;
                    return Err(proto("unsupported service"));
                }
                let mut b = vec![MSG_SERVICE_ACCEPT];
                put_str(&mut b, name.as_bytes());
                self.send(b).await
            }
            MSG_USERAUTH_REQUEST => self.userauth(&p[1..]).await,
            _ if self.phase == Phase::Auth => Err(proto("message before authentication")),
            MSG_GLOBAL_REQUEST => self.global_request(&p[1..]).await,
            MSG_CHANNEL_OPEN => {
                let mut r = Rd(&p[1..]);
                r.str()?;
                let sender = r.u32()?;
                let mut b = vec![MSG_CHANNEL_OPEN_FAILURE];
                put_u32(&mut b, sender);
                put_u32(&mut b, 1);
                put_str(&mut b, b"channels are opened by the server only");
                put_str(&mut b, b"");
                self.send(b).await
            }
            MSG_CHANNEL_OPEN_CONFIRMATION => {
                let mut r = Rd(&p[1..]);
                let (ours, theirs, window, max) = (r.u32()?, r.u32()?, r.u32()?, r.u32()?);
                let Some(c) = self.chans.get_mut(&ours) else { return Err(proto("unknown channel")) };
                c.remote_id = Some(theirs);
                c.window.add_permits(window as usize);
                if let Some((reply, events)) = c.pending.take() {
                    let opened = OpenedChannel { id: ours, events, window: c.window.clone(), max_packet: max.max(1) };
                    if reply.send(Ok(opened)).is_err() {
                        c.close_wanted = true;
                    }
                }
                if c.close_wanted {
                    self.close_channel(ours).await?;
                }
                Ok(())
            }
            MSG_CHANNEL_OPEN_FAILURE => {
                let mut r = Rd(&p[1..]);
                let ours = r.u32()?;
                r.u32()?;
                let why = printable(r.str().unwrap_or(""), 200);
                if let Some(c) = self.chans.remove(&ours)
                    && let Some((reply, _)) = c.pending
                {
                    let _ = reply.send(Err(format!("the agent refused the channel: {why}")));
                }
                Ok(())
            }
            MSG_CHANNEL_WINDOW_ADJUST => {
                let mut r = Rd(&p[1..]);
                let (ours, n) = (r.u32()?, r.u32()?);
                if let Some(c) = self.chans.get(&ours) {
                    // RFC 4254 5.2: a window never exceeds 2^32 - 1 bytes.
                    if c.window.available_permits() as u64 + u64::from(n) > u64::from(u32::MAX) {
                        return Err(proto("channel window overflow"));
                    }
                    c.window.add_permits(n as usize);
                }
                Ok(())
            }
            MSG_CHANNEL_DATA | MSG_CHANNEL_EXTENDED_DATA => {
                let mut r = Rd(&p[1..]);
                let ours = r.u32()?;
                if msg == MSG_CHANNEL_EXTENDED_DATA {
                    r.u32()?;
                }
                let data = r.bytes()?;
                if data.len() > LOCAL_MAX_PACKET as usize {
                    return Err(proto("channel packet too large"));
                }
                if let Some(c) = self.chans.get_mut(&ours) {
                    // The window bounds what we buffer for the channel.
                    c.recv_window =
                        c.recv_window.checked_sub(data.len() as u32).ok_or_else(|| proto("channel window exceeded"))?;
                    if msg == MSG_CHANNEL_DATA {
                        let _ = c.events.send(ChanEvent::Data(Bytes::copy_from_slice(data)));
                    } else {
                        // Not delivered: give the window back right away.
                        let n = data.len() as u32;
                        self.window_adjust(ours, n).await?;
                    }
                }
                Ok(())
            }
            MSG_CHANNEL_EOF => {
                let ours = Rd(&p[1..]).u32()?;
                if let Some(c) = self.chans.get(&ours) {
                    let _ = c.events.send(ChanEvent::Eof);
                }
                Ok(())
            }
            MSG_CHANNEL_CLOSE => {
                let ours = Rd(&p[1..]).u32()?;
                if let Some(c) = self.chans.remove(&ours)
                    && !c.sent_close
                    && let Some(theirs) = c.remote_id
                {
                    let mut b = vec![MSG_CHANNEL_CLOSE];
                    put_u32(&mut b, theirs);
                    self.send(b).await?;
                }
                Ok(())
            }
            MSG_CHANNEL_REQUEST => {
                let mut r = Rd(&p[1..]);
                let ours = r.u32()?;
                r.str()?;
                if r.bool()?
                    && let Some(theirs) = self.chans.get(&ours).and_then(|c| c.remote_id)
                {
                    let mut b = vec![MSG_CHANNEL_FAILURE];
                    put_u32(&mut b, theirs);
                    self.send(b).await?;
                }
                Ok(())
            }
            _ => {
                let mut b = vec![MSG_UNIMPLEMENTED];
                // Sequence number of the offending packet (best effort).
                put_u32(&mut b, 0);
                self.send(b).await
            }
        }
    }

    async fn userauth(&mut self, body: &[u8]) -> Result<(), SshError> {
        if self.phase != Phase::Auth {
            // Requests after success are ignored (RFC 4252 5.1).
            return Ok(());
        }
        let mut r = Rd(body);
        let user = r.str()?.to_owned();
        let service = r.str()?;
        let method = r.str()?;
        if method == "password" && service == "ssh-connection" {
            let _change = r.bool()?;
            let password = r.str()?.to_owned();
            if let Some(env) = self.hooks.authenticate(&user, &password) {
                self.env = Some(env);
                self.phase = Phase::Config;
                return self.send(vec![MSG_USERAUTH_SUCCESS]).await;
            }
            self.auth_failures += 1;
            tracing::warn!(user = %printable(&user, 64), "edge tunnel: authentication failed");
        }
        if self.auth_failures >= AUTH_ATTEMPTS {
            self.disconnect(14, "too many authentication failures").await?;
            return Err(proto("authentication failed"));
        }
        let mut b = vec![MSG_USERAUTH_FAILURE];
        put_str(&mut b, b"password");
        b.push(0);
        self.send(b).await
    }

    async fn global_request(&mut self, body: &[u8]) -> Result<(), SshError> {
        let mut r = Rd(body);
        let name = r.str()?.to_owned();
        let want_reply = r.bool()?;
        let data = r.rest();
        let (ok, payload): (bool, Vec<u8>) = match (name.as_str(), &self.phase) {
            ("config", Phase::Config) => {
                let env = self.env.ok_or_else(|| proto("no environment"))?;
                let remotes =
                    serde_json::from_slice::<ClientConfig>(data).ok().and_then(|c| c.remotes).unwrap_or_default();
                match self.hooks.configure(env, &remotes) {
                    Ok(target) => {
                        self.target = target;
                        (true, vec![])
                    }
                    Err(e) => (false, e.into_bytes()),
                }
            }
            ("ping", _) => (true, b"pong".to_vec()),
            _ => (false, vec![]),
        };
        if want_reply {
            let mut b = vec![if ok { MSG_REQUEST_SUCCESS } else { MSG_REQUEST_FAILURE }];
            // Like the reference tunnel server, a refusal carries its reason.
            b.extend_from_slice(&payload);
            self.send(b).await?;
        }
        if name == "config" && self.phase == Phase::Config {
            if !ok {
                return Err(proto("tunnel configuration refused"));
            }
            if let (Some(env), Some(h)) = (self.env, self.handle.take())
                && !self.hooks.ready(env, h)
            {
                self.disconnect(11, "a tunnel is already open for this environment").await?;
                return Err(proto("a tunnel is already open for this environment"));
            }
            self.phase = Phase::Open;
            if let Some(env) = self.env {
                self.open_guard = Some(OpenGuard { hooks: self.hooks.clone(), env, id: self.id });
            }
        }
        Ok(())
    }

    async fn window_adjust(&mut self, ours: u32, n: u32) -> Result<(), SshError> {
        if let Some(c) = self.chans.get_mut(&ours)
            && let Some(theirs) = c.remote_id
        {
            c.recv_window = c.recv_window.saturating_add(n);
            let mut b = vec![MSG_CHANNEL_WINDOW_ADJUST];
            put_u32(&mut b, theirs);
            put_u32(&mut b, n);
            self.send(b).await?;
        }
        Ok(())
    }

    async fn close_channel(&mut self, ours: u32) -> Result<(), SshError> {
        let Some(c) = self.chans.get_mut(&ours) else { return Ok(()) };
        c.close_wanted = true;
        match c.remote_id {
            Some(theirs) if !c.sent_close => {
                c.sent_close = true;
                let mut b = vec![MSG_CHANNEL_CLOSE];
                put_u32(&mut b, theirs);
                self.send(b).await
            }
            _ => Ok(()),
        }
    }

    async fn command(&mut self, c: Cmd) -> Result<(), SshError> {
        match c {
            Cmd::Open { target, reply } => {
                let target = if target.is_empty() { self.target.clone() } else { target };
                let ours = self.next_chan;
                self.next_chan = self.next_chan.wrapping_add(1);
                let (tx, rx) = mpsc::unbounded_channel();
                self.chans.insert(
                    ours,
                    Chan {
                        remote_id: None,
                        recv_window: LOCAL_WINDOW,
                        events: tx,
                        window: Arc::new(Semaphore::new(0)),
                        pending: Some((reply, rx)),
                        consumed: 0,
                        sent_close: false,
                        close_wanted: false,
                    },
                );
                let mut b = vec![MSG_CHANNEL_OPEN];
                put_str(&mut b, b"chisel");
                put_u32(&mut b, ours);
                put_u32(&mut b, LOCAL_WINDOW);
                put_u32(&mut b, LOCAL_MAX_PACKET);
                // Raw, not an SSH string: the client reads the extra data as the address.
                b.extend_from_slice(target.as_bytes());
                self.send(b).await
            }
            Cmd::Data { id, data } => {
                if let Some(theirs) = self.chans.get(&id).filter(|c| !c.sent_close).and_then(|c| c.remote_id) {
                    let mut b = Vec::with_capacity(data.len() + 9);
                    b.push(MSG_CHANNEL_DATA);
                    put_u32(&mut b, theirs);
                    put_str(&mut b, &data);
                    self.send(b).await?;
                }
                Ok(())
            }
            Cmd::Eof { id } => {
                if let Some(theirs) = self.chans.get(&id).filter(|c| !c.sent_close).and_then(|c| c.remote_id) {
                    let mut b = vec![MSG_CHANNEL_EOF];
                    put_u32(&mut b, theirs);
                    self.send(b).await?;
                }
                Ok(())
            }
            Cmd::Close { id } => self.close_channel(id).await,
            Cmd::Consumed { id, n } => {
                let Some(c) = self.chans.get_mut(&id) else { return Ok(()) };
                c.consumed += n;
                if c.consumed >= LOCAL_WINDOW / 2 {
                    let n = std::mem::take(&mut c.consumed);
                    self.window_adjust(id, n).await?;
                }
                Ok(())
            }
            Cmd::Disconnect => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mpint_encoding() {
        let mut b = vec![];
        put_mpint(&mut b, &[0, 0, 0x7f]);
        assert_eq!(b, [0, 0, 0, 1, 0x7f]);
        let mut b = vec![];
        put_mpint(&mut b, &[0x80, 1]);
        assert_eq!(b, [0, 0, 0, 3, 0, 0x80, 1]);
        let mut b = vec![];
        put_mpint(&mut b, &[0, 0]);
        assert_eq!(b, [0, 0, 0, 0]);
    }

    #[test]
    fn negotiation_prefers_the_client_order() {
        let mut client = vec![MSG_KEXINIT];
        client.extend_from_slice(&[0; 16]);
        for l in [
            "curve25519-sha256,ext-info-c,kex-strict-c-v00@openssh.com",
            "ssh-ed25519",
            "aes256-gcm@openssh.com,aes128-gcm@openssh.com",
            "chacha20-poly1305@openssh.com,aes128-gcm@openssh.com",
        ] {
            put_str(&mut client, l.as_bytes());
        }
        let a = agree(&client).unwrap();
        assert_eq!(a.cipher_in, "aes256-gcm@openssh.com");
        assert_eq!(a.cipher_out, "aes128-gcm@openssh.com");
        assert!(a.strict);
        let mut bad = vec![MSG_KEXINIT];
        bad.extend_from_slice(&[0; 16]);
        for l in ["diffie-hellman-group14-sha256", "ssh-ed25519", "aes128-ctr", "aes128-ctr"] {
            put_str(&mut bad, l.as_bytes());
        }
        assert!(agree(&bad).is_err());
    }

    #[test]
    fn fingerprint_is_padded_base64_of_sha256() {
        let k = HostKey::from_seed([1; 32]);
        let fp = k.fingerprint();
        assert_eq!(fp.len(), 44);
        assert!(fp.ends_with('='));
        assert_eq!(HostKey::from_seed(k.seed()).fingerprint(), fp);
    }

    #[tokio::test]
    async fn packets_round_trip_plain_and_sealed() {
        let (a, b) = tokio::io::duplex(1 << 16);
        let mut w = PacketWriter::new(a);
        let mut r = PacketReader::new(b);
        w.write(b"\x02hello").await.unwrap();
        assert_eq!(r.read().await.unwrap(), b"\x02hello");
        let key = [9u8; 32];
        let iv = [3u8; 12];
        w.keys = Some(Keys::new("aes256-gcm@openssh.com", &key, &iv).unwrap());
        r.keys = Some(Keys::new("aes256-gcm@openssh.com", &key, &iv).unwrap());
        for n in [0usize, 1, 15, 16, 17, 5000] {
            let msg = vec![0x5e; n + 1];
            w.write(&msg).await.unwrap();
            assert_eq!(r.read().await.unwrap(), msg);
        }
        // A different key fails authentication.
        r.keys = Some(Keys::new("aes256-gcm@openssh.com", &[8u8; 32], &iv).unwrap());
        w.write(b"\x02x").await.unwrap();
        assert!(r.read().await.is_err());
    }

    #[test]
    fn derivation_extends_past_one_hash() {
        let k = derive(&[5; 32], &[6; 32], b'C', &[7; 32], 64);
        assert_eq!(k.len(), 64);
        assert_eq!(&k[..32], &derive(&[5; 32], &[6; 32], b'C', &[7; 32], 32)[..]);
    }
}
