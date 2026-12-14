//! The client address of a request: the TCP peer, or, when the peer is a trusted
//! reverse proxy, the last address in `X-Forwarded-For` that is not itself a trusted
//! proxy. Used for the login rate limit and the sign-in log; a client-supplied header
//! is never believed unless a trusted proxy relayed it.

use std::net::{IpAddr, SocketAddr};
use std::str::FromStr;

use axum::extract::{ConnectInfo, FromRequestParts};
use axum::http::HeaderMap;
use axum::http::request::Parts;

use crate::state::AppState;

/// An IP network (`10.42.0.0/16`, `::1/128`, or a bare address).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cidr {
    net: IpAddr,
    prefix: u8,
}

impl FromStr for Cidr {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (addr, prefix) = match s.trim().split_once('/') {
            Some((a, p)) => (a, Some(p)),
            None => (s.trim(), None),
        };
        let net: IpAddr = addr.parse().map_err(|_| format!("invalid address in {s:?}"))?;
        let max = if net.is_ipv4() { 32 } else { 128 };
        let prefix = match prefix {
            Some(p) => p.parse::<u8>().ok().filter(|p| *p <= max).ok_or_else(|| format!("invalid prefix in {s:?}"))?,
            None => max,
        };
        Ok(Cidr { net, prefix })
    }
}

impl Cidr {
    pub fn contains(&self, ip: IpAddr) -> bool {
        let ip = match ip {
            IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
            v4 => v4,
        };
        match (self.net, ip) {
            (IpAddr::V4(n), IpAddr::V4(a)) => {
                let mask = if self.prefix == 0 { 0 } else { u32::MAX << (32 - u32::from(self.prefix)) };
                u32::from(n) & mask == u32::from(a) & mask
            }
            (IpAddr::V6(n), IpAddr::V6(a)) => {
                let mask = if self.prefix == 0 { 0 } else { u128::MAX << (128 - u32::from(self.prefix)) };
                u128::from(n) & mask == u128::from(a) & mask
            }
            _ => false,
        }
    }
}

/// Resolves the client address from the peer and the forwarding header.
pub fn resolve(peer: Option<IpAddr>, headers: &HeaderMap, trusted: &[Cidr]) -> String {
    let is_trusted = |ip: IpAddr| trusted.iter().any(|c| c.contains(ip));
    let Some(peer) = peer else {
        // In-process calls (tests, MCP) have no peer.
        return String::new();
    };
    if !is_trusted(peer) {
        return peer.to_string();
    }
    let hops: Vec<IpAddr> = headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .filter_map(|s| s.trim().parse().ok())
        .collect();
    hops.iter().rev().copied().find(|ip| !is_trusted(*ip)).or(hops.first().copied()).unwrap_or(peer).to_string()
}

/// Extractor: the client address as text (empty when unknown).
#[derive(Debug, Clone)]
pub struct ClientIp(pub String);

impl FromRequestParts<AppState> for ClientIp {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let peer = parts.extensions.get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip());
        Ok(ClientIp(resolve(peer, &parts.headers, &state.config().trusted_proxies)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(xff: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert("x-forwarded-for", xff.parse().unwrap());
        h
    }

    #[test]
    fn cidrs() {
        let c: Cidr = "10.42.0.0/16".parse().unwrap();
        assert!(c.contains("10.42.3.4".parse().unwrap()) && !c.contains("10.43.0.1".parse().unwrap()));
        assert!(c.contains("::ffff:10.42.0.9".parse().unwrap()), "IPv4-mapped");
        let one: Cidr = "::1".parse().unwrap();
        assert!(one.contains("::1".parse().unwrap()) && !one.contains("::2".parse().unwrap()));
        assert!("10.0.0.0/33".parse::<Cidr>().is_err() && "x/8".parse::<Cidr>().is_err());
        assert!("0.0.0.0/0".parse::<Cidr>().unwrap().contains("8.8.8.8".parse().unwrap()));
    }

    #[test]
    fn forwarded_for_only_from_trusted_proxies() {
        let trusted = ["10.42.0.0/16".parse().unwrap()];
        let direct = Some("203.0.113.9".parse().unwrap());
        assert_eq!(resolve(direct, &h("1.2.3.4"), &trusted), "203.0.113.9", "spoofed header ignored");
        let proxy = Some("10.42.0.7".parse().unwrap());
        // The client prepended a fake hop; the proxy appended the real one.
        assert_eq!(resolve(proxy, &h("1.2.3.4, 198.51.100.5"), &trusted), "198.51.100.5");
        assert_eq!(resolve(proxy, &h("198.51.100.5, 10.42.1.1"), &trusted), "198.51.100.5");
        assert_eq!(resolve(proxy, &HeaderMap::new(), &trusted), "10.42.0.7");
        assert_eq!(resolve(None, &h("1.2.3.4"), &trusted), "");
    }
}
