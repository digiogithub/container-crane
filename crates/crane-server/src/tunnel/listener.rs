//! Accept side of the tunnel listener: caps simultaneous connections (in all and per
//! source address) and drops a connection that has not been answered (HTTP upgrade
//! or `/health`) within the handshake time, so idle sockets cannot pile up before the
//! SSH handshake timeout takes over.

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use super::Limits;

type PerIp = Arc<Mutex<HashMap<IpAddr, usize>>>;

pub(crate) struct LimitedListener {
    inner: TcpListener,
    all: Arc<Semaphore>,
    per_ip: PerIp,
    limits: Limits,
}

impl LimitedListener {
    pub(crate) fn new(inner: TcpListener, limits: Limits) -> Self {
        Self { inner, all: Arc::new(Semaphore::new(limits.max_connections)), per_ip: PerIp::default(), limits }
    }

    /// Takes a slot for a connection from `ip`, if any is free.
    fn admit(&self, ip: IpAddr) -> Option<Slot> {
        let permit = self.all.clone().try_acquire_owned().ok()?;
        let mut m = self.per_ip.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let n = m.entry(ip).or_default();
        if *n >= self.limits.max_per_ip {
            return None;
        }
        *n += 1;
        Some(Slot { _permit: permit, per_ip: self.per_ip.clone(), ip })
    }
}

/// A connection's share of the limits, given back when the connection ends.
struct Slot {
    _permit: OwnedSemaphorePermit,
    per_ip: PerIp,
    ip: IpAddr,
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut m = self.per_ip.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(n) = m.get_mut(&self.ip) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                m.remove(&self.ip);
            }
        }
    }
}

impl axum::serve::Listener for LimitedListener {
    type Io = Limited;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            let (tcp, addr) = match self.inner.accept().await {
                Ok(c) => c,
                Err(e) => {
                    tracing::debug!(error = %e, "tunnel listener accept failed");
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    continue;
                }
            };
            match self.admit(addr.ip()) {
                Some(slot) => {
                    let answer_by = Box::pin(tokio::time::sleep(self.limits.handshake));
                    return (Limited { tcp, _slot: slot, answer_by: Some(answer_by) }, addr);
                }
                None => {
                    tracing::debug!(peer = %addr.ip(), "tunnel connection refused: too many connections");
                    drop(tcp);
                }
            }
        }
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.inner.local_addr()
    }
}

/// An admitted connection. Until the server first writes to it, reads fail once the
/// handshake time is over.
pub(crate) struct Limited {
    tcp: TcpStream,
    _slot: Slot,
    answer_by: Option<Pin<Box<tokio::time::Sleep>>>,
}

impl AsyncRead for Limited {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        if let Some(t) = self.answer_by.as_mut()
            && t.as_mut().poll(cx).is_ready()
        {
            return Poll::Ready(Err(io::ErrorKind::TimedOut.into()));
        }
        Pin::new(&mut self.tcp).poll_read(cx, buf)
    }
}

impl AsyncWrite for Limited {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        let r = Pin::new(&mut self.tcp).poll_write(cx, buf);
        if matches!(r, Poll::Ready(Ok(n)) if n > 0) {
            self.answer_by = None;
        }
        r
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.tcp).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.tcp).poll_shutdown(cx)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let r = Pin::new(&mut self.tcp).poll_write_vectored(cx, bufs);
        if matches!(r, Poll::Ready(Ok(n)) if n > 0) {
            self.answer_by = None;
        }
        r
    }

    fn is_write_vectored(&self) -> bool {
        self.tcp.is_write_vectored()
    }
}
