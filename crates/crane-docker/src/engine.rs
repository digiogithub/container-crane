//! Engine endpoints and the HTTP client that reaches them.

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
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
    /// `tcp://host:2375` (plain HTTP). TLS lands with remote environments (CRANE-US-0013).
    Tcp { host: String, port: u16 },
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum EngineError {
    #[error("unsupported engine URL: {0}")]
    Unsupported(String),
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
        }
    }
}

impl hyper::rt::Write for EngineStream {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        match self.get_mut() {
            EngineStream::Unix(s) => Pin::new(s).poll_write(cx, buf),
            EngineStream::Tcp(s) => Pin::new(s).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            EngineStream::Unix(s) => Pin::new(s).poll_flush(cx),
            EngineStream::Tcp(s) => Pin::new(s).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            EngineStream::Unix(s) => Pin::new(s).poll_shutdown(cx),
            EngineStream::Tcp(s) => Pin::new(s).poll_shutdown(cx),
        }
    }
}

/// Connector that ignores the request authority and dials the configured engine.
#[derive(Debug, Clone)]
pub struct EngineConnector {
    addr: EngineAddr,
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
        Box::pin(async move {
            Ok(match addr {
                EngineAddr::Unix(p) => EngineStream::Unix(TokioIo::new(tokio::net::UnixStream::connect(p).await?)),
                EngineAddr::Tcp { host, port } => {
                    let s = tokio::net::TcpStream::connect((host.as_str(), port)).await?;
                    s.set_nodelay(true)?;
                    EngineStream::Tcp(TokioIo::new(s))
                }
            })
        })
    }
}

/// HTTP client bound to one engine.
pub type EngineClient<B> = Client<EngineConnector, B>;

/// Builds a pooled client for an engine.
pub fn client<B>(addr: &EngineAddr) -> EngineClient<B>
where
    B: hyper::body::Body + Send + 'static + Unpin,
    B::Data: Send,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    Client::builder(TokioExecutor::new()).build(EngineConnector { addr: addr.clone() })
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
}
