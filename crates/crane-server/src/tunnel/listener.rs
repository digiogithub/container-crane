//! Accept side of the tunnel listener: caps simultaneous connections (in all, and per
//! source address until the tunnel is open) and drops a connection that has not been
//! upgraded to a websocket within the handshake time, so idle or trickling sockets
//! (including keep-alive connections after a plain answer such as `/health`) cannot
//! pile up before the SSH handshake timeout takes over. IPv6 sources count per /64.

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

/// The address a source counts under: IPv4 as is (also when IPv4-mapped), IPv6 by
/// its /64 (one host usually holds a whole /64).
fn source_key(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(_) => ip,
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => {
                let mut seg = v6.segments();
                seg[4..].fill(0);
                IpAddr::V6(seg.into())
            }
        },
    }
}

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
    fn admit(&self, ip: IpAddr) -> Option<(OwnedSemaphorePermit, IpSlot)> {
        let permit = self.all.clone().try_acquire_owned().ok()?;
        let ip = source_key(ip);
        let mut m = self.per_ip.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let n = m.entry(ip).or_default();
        if *n >= self.limits.max_per_ip {
            return None;
        }
        *n += 1;
        Some((permit, IpSlot { per_ip: self.per_ip.clone(), ip }))
    }
}

/// A connection's share of its source address's limit. Given back when the
/// connection ends or, earlier, once its tunnel is open (agents behind one NAT must
/// not be capped for the tunnels' lifetime).
pub(crate) struct IpSlot {
    per_ip: PerIp,
    ip: IpAddr,
}

/// Lets the session give back its [`IpSlot`] (handed to handlers as connect info).
#[derive(Clone, Default)]
pub(crate) struct SlotHandle(Arc<Mutex<Option<IpSlot>>>);

impl SlotHandle {
    pub(crate) fn release(&self) {
        let slot = self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
        drop(slot);
    }
}

impl axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, LimitedListener>> for SlotHandle {
    fn connect_info(stream: axum::serve::IncomingStream<'_, LimitedListener>) -> Self {
        stream.io().slot.clone()
    }
}

impl Drop for IpSlot {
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
                Some((permit, slot)) => {
                    let upgrade_by = Box::pin(tokio::time::sleep(self.limits.handshake));
                    let slot = SlotHandle(Arc::new(Mutex::new(Some(slot))));
                    return (Limited { tcp, _permit: permit, slot, upgrade_by: Some(upgrade_by) }, addr);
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

/// An admitted connection. Until the server answers with `101 Switching Protocols`,
/// reads fail once the handshake time is over (whatever else was answered before).
pub(crate) struct Limited {
    tcp: TcpStream,
    _permit: OwnedSemaphorePermit,
    slot: SlotHandle,
    upgrade_by: Option<Pin<Box<tokio::time::Sleep>>>,
}

/// Whether `written` starts an upgrade answer (the server writes each response head in
/// one go; bodies are ours, never `HTTP/1.1 101`).
fn is_upgrade_answer(written: &[u8]) -> bool {
    written.starts_with(b"HTTP/1.1 101 ")
}

impl Drop for Limited {
    fn drop(&mut self) {
        self.slot.release();
    }
}

impl AsyncRead for Limited {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        if let Some(t) = self.upgrade_by.as_mut()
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
        if matches!(r, Poll::Ready(Ok(n)) if n > 0) && is_upgrade_answer(buf) {
            self.upgrade_by = None;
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
        let first = bufs.iter().find(|b| !b.is_empty());
        if matches!(r, Poll::Ready(Ok(n)) if n > 0) && first.is_some_and(|b| is_upgrade_answer(b)) {
            self.upgrade_by = None;
        }
        r
    }

    fn is_write_vectored(&self) -> bool {
        self.tcp.is_write_vectored()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sources_count_per_address_and_ipv6_prefix() {
        let k = |s: &str| source_key(s.parse().unwrap());
        assert_eq!(k("10.0.0.5"), k("10.0.0.5"));
        assert_ne!(k("10.0.0.5"), k("10.0.0.6"));
        assert_eq!(k("2001:db8:1:2::1"), k("2001:db8:1:2:ffff::9"));
        assert_ne!(k("2001:db8:1:2::1"), k("2001:db8:1:3::1"));
        assert_eq!(k("::ffff:10.0.0.5"), k("10.0.0.5"));
        assert!(is_upgrade_answer(b"HTTP/1.1 101 Switching Protocols\r\n"));
        assert!(!is_upgrade_answer(b"HTTP/1.1 200 OK\r\n"));
    }
}
