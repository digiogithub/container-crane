//! In-memory login rate limiting (token bucket per key, e.g. IP or username).

use std::collections::HashMap;
use std::sync::Mutex;

/// Allows `burst` attempts, refilled at `per_sec` tokens per second.
#[derive(Debug)]
pub struct RateLimiter {
    burst: f64,
    per_sec: f64,
    buckets: Mutex<HashMap<String, (f64, f64)>>,
}

impl RateLimiter {
    pub fn new(burst: u32, per_sec: f64) -> Self {
        Self { burst: burst as f64, per_sec, buckets: Mutex::new(HashMap::new()) }
    }

    /// Takes one token for `key` at time `now` (seconds, monotonic). Returns false when
    /// the caller must be throttled.
    pub fn check(&self, key: &str, now: f64) -> bool {
        let mut map = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() > 100_000 {
            // Bound memory: drop buckets that are full again.
            let (burst, rate) = (self.burst, self.per_sec);
            map.retain(|_, (tokens, at)| (*tokens + (now - *at) * rate) < burst);
        }
        let (tokens, at) = map.entry(key.to_owned()).or_insert((self.burst, now));
        *tokens = (*tokens + (now - *at) * self.per_sec).min(self.burst);
        *at = now;
        if *tokens >= 1.0 {
            *tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn throttles_after_burst_and_refills() {
        let r = RateLimiter::new(3, 0.5);
        assert!(r.check("ip", 0.0));
        assert!(r.check("ip", 0.0));
        assert!(r.check("ip", 0.0));
        assert!(!r.check("ip", 0.0));
        assert!(r.check("other", 0.0));
        assert!(r.check("ip", 2.0));
        assert!(!r.check("ip", 2.0));
    }
}
