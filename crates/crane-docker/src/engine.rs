//! Engine endpoints and the HTTP client that reaches them.

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use http::Uri;
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::{Connected, Connection};
use hyper_util::rt::{TokioExecutor, TokioIo};

/// Where an engine listens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineAddr {
    /// `unix:///var/run/docker.sock`
    Unix(PathBuf),
    /// `tcp://host:port`: plain HTTP, or TLS when the client is built with [`EngineTls`].
    Tcp { host: String, port: u16 },
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum EngineError {
    #[error("unsupported engine URL: {0}")]
    Unsupported(String),
    #[error("invalid TLS material: {0}")]
    Tls(String),
}

/// PEM material for a TLS-protected engine (`dockerd --tlsverify`).
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct TlsMaterial {
    /// CA that signed the engine certificate; the system roots are used when absent.
    pub ca_pem: Option<String>,
    /// Client certificate and key (mutual TLS).
    pub cert_pem: Option<String>,
    pub key_pem: Option<String>,
    /// Accept any server certificate (still encrypted, not authenticated).
    #[serde(default)]
    pub skip_verify: bool,
}

impl std::fmt::Debug for TlsMaterial {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TlsMaterial")
            .field("ca", &self.ca_pem.is_some())
            .field("client_cert", &self.cert_pem.is_some())
            .field("skip_verify", &self.skip_verify)
            .finish_non_exhaustive()
    }
}

/// Ready-to-use TLS client configuration for one engine.
#[derive(Clone)]
pub struct EngineTls {
    config: Arc<rustls::ClientConfig>,
    server_name: rustls_pki_types::ServerName<'static>,
}

impl std::fmt::Debug for EngineTls {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EngineTls").field("server_name", &self.server_name).finish_non_exhaustive()
    }
}

/// Accepts any certificate but still checks handshake signatures (TLSSkipVerify).
#[derive(Debug)]
struct NoVerify(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for NoVerify {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls_pki_types::CertificateDer<'_>,
        _intermediates: &[rustls_pki_types::CertificateDer<'_>],
        _server_name: &rustls_pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls_pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls_pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls_pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

fn tls_err(e: impl std::fmt::Display) -> EngineError {
    EngineError::Tls(e.to_string())
}

/// Accepts exactly one certificate, by SHA-256 of its DER (agents' self-signed certs).
#[derive(Debug)]
struct Pinned {
    sha256: [u8; 32],
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl rustls::client::danger::ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &rustls_pki_types::CertificateDer<'_>,
        _intermediates: &[rustls_pki_types::CertificateDer<'_>],
        _server_name: &rustls_pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls_pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        use sha2::Digest;
        if sha2::Sha256::digest(end_entity.as_ref()).as_slice() == self.sha256 {
            Ok(rustls::client::danger::ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General("certificate does not match the pinned fingerprint".into()))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls_pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls_pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

impl EngineTls {
    /// TLS that trusts only the certificate with this hex SHA-256 fingerprint.
    pub fn pinned(sha256_hex: &str, host: &str) -> Result<Self, EngineError> {
        let bytes: Vec<u8> = (0..sha256_hex.len())
            .step_by(2)
            .map(|i| sha256_hex.get(i..i + 2).and_then(|h| u8::from_str_radix(h, 16).ok()))
            .collect::<Option<_>>()
            .ok_or_else(|| EngineError::Tls("invalid fingerprint".into()))?;
        let sha256: [u8; 32] = bytes.try_into().map_err(|_| EngineError::Tls("invalid fingerprint".into()))?;
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let config = rustls::ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .map_err(tls_err)?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Pinned { sha256, provider }))
            .with_no_client_auth();
        let server_name = rustls_pki_types::ServerName::try_from(host.to_owned()).map_err(tls_err)?;
        Ok(Self { config: Arc::new(config), server_name })
    }

    pub fn new(m: &TlsMaterial, host: &str) -> Result<Self, EngineError> {
        use rustls_pki_types::pem::PemObject;
        use rustls_pki_types::{CertificateDer, PrivateKeyDer};

        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let builder = rustls::ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .map_err(tls_err)?;
        let builder = if m.skip_verify {
            builder.dangerous().with_custom_certificate_verifier(Arc::new(NoVerify(provider)))
        } else {
            let mut roots = rustls::RootCertStore::empty();
            match &m.ca_pem {
                Some(ca) => {
                    for c in CertificateDer::pem_slice_iter(ca.as_bytes()) {
                        roots.add(c.map_err(tls_err)?).map_err(tls_err)?;
                    }
                    if roots.is_empty() {
                        return Err(EngineError::Tls("the CA bundle holds no certificate".into()));
                    }
                }
                None => {
                    for c in rustls_native_certs::load_native_certs().certs {
                        let _ = roots.add(c);
                    }
                }
            }
            builder.with_root_certificates(roots)
        };
        let config = match (&m.cert_pem, &m.key_pem) {
            (Some(cert), Some(key)) => {
                let chain =
                    CertificateDer::pem_slice_iter(cert.as_bytes()).collect::<Result<Vec<_>, _>>().map_err(tls_err)?;
                let key = PrivateKeyDer::from_pem_slice(key.as_bytes()).map_err(tls_err)?;
                builder.with_client_auth_cert(chain, key).map_err(tls_err)?
            }
            (None, None) => builder.with_no_client_auth(),
            _ => return Err(EngineError::Tls("client certificate and key must be given together".into())),
        };
        let server_name = rustls_pki_types::ServerName::try_from(host.to_owned()).map_err(tls_err)?;
        Ok(Self { config: Arc::new(config), server_name })
    }
}

impl EngineAddr {
    /// Parses an environment URL.
    pub fn parse(url: &str) -> Result<Self, EngineError> {
        if let Some(p) = url.strip_prefix("unix://") {
            if p.is_empty() {
                return Err(EngineError::Unsupported(url.into()));
            }
            return Ok(EngineAddr::Unix(PathBuf::from(p)));
        }
        if let Some(rest) = url.strip_prefix("tcp://") {
            let rest = rest.trim_end_matches('/');
            let (host, port) = match rest.rsplit_once(':') {
                Some((h, p)) => (h, p.parse().map_err(|_| EngineError::Unsupported(url.into()))?),
                None => (rest, 2375),
            };
            if host.is_empty() {
                return Err(EngineError::Unsupported(url.into()));
            }
            return Ok(EngineAddr::Tcp { host: host.into(), port });
        }
        Err(EngineError::Unsupported(url.into()))
    }

    /// Base URI requests are sent to (the authority is ignored for unix sockets).
    pub fn base(&self) -> String {
        match self {
            EngineAddr::Unix(_) => "http://docker".into(),
            EngineAddr::Tcp { host, port } => format!("http://{host}:{port}"),
        }
    }
}

/// A stream to an engine: unix socket or TCP.
pub enum EngineStream {
    Unix(TokioIo<tokio::net::UnixStream>),
    Tcp(TokioIo<tokio::net::TcpStream>),
    Tls(Box<TokioIo<tokio_rustls::client::TlsStream<tokio::net::TcpStream>>>),
}

impl Connection for EngineStream {
    fn connected(&self) -> Connected {
        Connected::new()
    }
}

impl hyper::rt::Read for EngineStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: hyper::rt::ReadBufCursor<'_>,
    ) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            EngineStream::Unix(s) => Pin::new(s).poll_read(cx, buf),
            EngineStream::Tcp(s) => Pin::new(s).poll_read(cx, buf),
            EngineStream::Tls(s) => Pin::new(s.as_mut()).poll_read(cx, buf),
        }
    }
}

impl hyper::rt::Write for EngineStream {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        match self.get_mut() {
            EngineStream::Unix(s) => Pin::new(s).poll_write(cx, buf),
            EngineStream::Tcp(s) => Pin::new(s).poll_write(cx, buf),
            EngineStream::Tls(s) => Pin::new(s.as_mut()).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            EngineStream::Unix(s) => Pin::new(s).poll_flush(cx),
            EngineStream::Tcp(s) => Pin::new(s).poll_flush(cx),
            EngineStream::Tls(s) => Pin::new(s.as_mut()).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            EngineStream::Unix(s) => Pin::new(s).poll_shutdown(cx),
            EngineStream::Tcp(s) => Pin::new(s).poll_shutdown(cx),
            EngineStream::Tls(s) => Pin::new(s.as_mut()).poll_shutdown(cx),
        }
    }
}

/// Connector that ignores the request authority and dials the configured engine.
#[derive(Debug, Clone)]
pub struct EngineConnector {
    addr: EngineAddr,
    tls: Option<EngineTls>,
}

impl tower_service::Service<Uri> for EngineConnector {
    type Response = EngineStream;
    type Error = std::io::Error;
    type Future = Pin<Box<dyn Future<Output = std::io::Result<EngineStream>> + Send>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, _uri: Uri) -> Self::Future {
        let addr = self.addr.clone();
        let tls = self.tls.clone();
        Box::pin(async move {
            Ok(match addr {
                EngineAddr::Unix(p) => EngineStream::Unix(TokioIo::new(tokio::net::UnixStream::connect(p).await?)),
                EngineAddr::Tcp { host, port } => {
                    let s = tokio::net::TcpStream::connect((host.as_str(), port)).await?;
                    s.set_nodelay(true)?;
                    match tls {
                        None => EngineStream::Tcp(TokioIo::new(s)),
                        Some(t) => {
                            let c = tokio_rustls::TlsConnector::from(t.config).connect(t.server_name, s).await?;
                            EngineStream::Tls(Box::new(TokioIo::new(c)))
                        }
                    }
                }
            })
        })
    }
}

/// HTTP client bound to one engine; adds fixed headers (agent authentication) to every
/// request.
pub struct EngineClient<B> {
    inner: Client<EngineConnector, B>,
    headers: Arc<Vec<(http::HeaderName, http::HeaderValue)>>,
}

impl<B> Clone for EngineClient<B> {
    fn clone(&self) -> Self {
        Self { inner: self.inner.clone(), headers: self.headers.clone() }
    }
}

impl<B> std::fmt::Debug for EngineClient<B> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EngineClient").field("extra_headers", &self.headers.len()).finish_non_exhaustive()
    }
}

impl<B> EngineClient<B>
where
    B: hyper::body::Body + Send + 'static + Unpin,
    B::Data: Send,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    /// Sends a request (any header with the same name as a fixed one is replaced).
    pub fn request(&self, mut req: http::Request<B>) -> hyper_util::client::legacy::ResponseFuture {
        for (k, v) in self.headers.iter() {
            req.headers_mut().insert(k.clone(), v.clone());
        }
        self.inner.request(req)
    }

    /// Same client with one more fixed header (replacing one of the same name).
    pub fn with_header(&self, name: http::HeaderName, value: http::HeaderValue) -> Self {
        let mut headers: Vec<_> = self.headers.iter().filter(|(k, _)| *k != name).cloned().collect();
        headers.push((name, value));
        Self { inner: self.inner.clone(), headers: Arc::new(headers) }
    }

    /// Same client with fixed headers added to every request.
    pub fn with_headers(mut self, headers: Vec<(http::HeaderName, http::HeaderValue)>) -> Self {
        self.headers = Arc::new(headers);
        self
    }
}

/// Builds a pooled client for an engine (`tls` only applies to TCP engines).
pub fn client<B>(addr: &EngineAddr, tls: Option<EngineTls>) -> EngineClient<B>
where
    B: hyper::body::Body + Send + 'static + Unpin,
    B::Data: Send,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    EngineClient {
        inner: Client::builder(TokioExecutor::new()).build(EngineConnector { addr: addr.clone(), tls }),
        headers: Arc::new(Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_engine_urls() {
        assert_eq!(
            EngineAddr::parse("unix:///var/run/docker.sock").unwrap(),
            EngineAddr::Unix("/var/run/docker.sock".into())
        );
        assert_eq!(
            EngineAddr::parse("tcp://10.0.0.5:2376").unwrap(),
            EngineAddr::Tcp { host: "10.0.0.5".into(), port: 2376 }
        );
        assert_eq!(
            EngineAddr::parse("tcp://dockerhost").unwrap(),
            EngineAddr::Tcp { host: "dockerhost".into(), port: 2375 }
        );
        assert!(EngineAddr::parse("https://x").is_err());
        assert!(EngineAddr::parse("unix://").is_err());
        assert!(EngineAddr::parse("tcp://:1").is_err());
    }

    struct Pki {
        ca_pem: String,
        server: (String, String),
        client: (String, String),
    }

    fn pki() -> Pki {
        use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
        let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
        ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let ca_key = KeyPair::generate().unwrap();
        let ca = ca_params.self_signed(&ca_key).unwrap();
        let issuer = Issuer::new(ca_params, ca_key);
        let leaf = |name: &str| {
            let k = KeyPair::generate().unwrap();
            let c = CertificateParams::new(vec![name.to_owned()]).unwrap().signed_by(&k, &issuer).unwrap();
            (c.pem(), k.serialize_pem())
        };
        Pki { ca_pem: ca.pem(), server: leaf("localhost"), client: leaf("client") }
    }

    /// One-shot HTTPS server requiring a client certificate signed by the CA.
    async fn serve_once(p: &Pki) -> u16 {
        use rustls_pki_types::pem::PemObject;
        use rustls_pki_types::{CertificateDer, PrivateKeyDer};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let mut roots = rustls::RootCertStore::empty();
        roots.add(CertificateDer::from_pem_slice(p.ca_pem.as_bytes()).unwrap()).unwrap();
        let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider.clone())
            .build()
            .unwrap();
        let cfg = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_client_cert_verifier(verifier)
            .with_single_cert(
                vec![CertificateDer::from_pem_slice(p.server.0.as_bytes()).unwrap()],
                PrivateKeyDer::from_pem_slice(p.server.1.as_bytes()).unwrap(),
            )
            .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(cfg));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((s, _)) = l.accept().await {
                let Ok(mut tls) = acceptor.accept(s).await else { continue };
                let mut buf = [0u8; 1024];
                let _ = tls.read(&mut buf).await;
                let _ = tls.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nOK").await;
                let _ = tls.shutdown().await;
            }
        });
        port
    }

    async fn ping(port: u16, m: &TlsMaterial) -> Result<String, String> {
        use http_body_util::BodyExt;
        let addr = EngineAddr::Tcp { host: "localhost".into(), port };
        let tls = EngineTls::new(m, "localhost").map_err(|e| e.to_string())?;
        let c: EngineClient<http_body_util::Empty<bytes::Bytes>> = client(&addr, Some(tls));
        let req = http::Request::get(format!("{}/_ping", addr.base())).body(http_body_util::Empty::new()).unwrap();
        let res = c.request(req).await.map_err(|e| format!("{e:?}"))?;
        let body = res.into_body().collect().await.map_err(|e| e.to_string())?.to_bytes();
        Ok(String::from_utf8_lossy(&body).into_owned())
    }

    #[tokio::test]
    async fn mutual_tls_engines() {
        let p = pki();
        let port = serve_once(&p).await;
        let full = TlsMaterial {
            ca_pem: Some(p.ca_pem.clone()),
            cert_pem: Some(p.client.0.clone()),
            key_pem: Some(p.client.1.clone()),
            skip_verify: false,
        };
        assert_eq!(ping(port, &full).await.unwrap(), "OK");
        // The engine refuses clients without a certificate.
        let anonymous = TlsMaterial { cert_pem: None, key_pem: None, ..full.clone() };
        assert!(ping(port, &anonymous).await.is_err());
        // An unknown CA is refused unless verification is skipped.
        let other = pki();
        let wrong_ca = TlsMaterial { ca_pem: Some(other.ca_pem.clone()), ..full.clone() };
        assert!(ping(port, &wrong_ca).await.is_err());
        let skip = TlsMaterial { ca_pem: None, skip_verify: true, ..full.clone() };
        assert_eq!(ping(port, &skip).await.unwrap(), "OK");
        // Bad material is reported before connecting.
        let half = TlsMaterial { key_pem: None, ..full.clone() };
        assert!(matches!(EngineTls::new(&half, "localhost"), Err(EngineError::Tls(_))));
        let junk = TlsMaterial { ca_pem: Some("junk".into()), ..full };
        assert!(matches!(EngineTls::new(&junk, "localhost"), Err(EngineError::Tls(_))));
    }
}
