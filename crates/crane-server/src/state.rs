//! Shared application state.

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use anyhow::Context;

use crate::config::Config;

/// State shared by every handler.
#[derive(Debug, Clone)]
pub struct AppState {
    inner: Arc<Inner>,
}

#[derive(Debug)]
struct Inner {
    config: Config,
    instance_id: String,
    started: Instant,
}

impl AppState {
    pub fn new(config: Config, instance_id: String) -> Self {
        Self {
            inner: Arc::new(Inner {
                config,
                instance_id,
                started: Instant::now(),
            }),
        }
    }

    pub fn config(&self) -> &Config {
        &self.inner.config
    }

    pub fn instance_id(&self) -> &str {
        &self.inner.instance_id
    }

    pub fn uptime_secs(&self) -> u64 {
        self.inner.started.elapsed().as_secs()
    }
}

/// Reads the instance id from `<data>/instance-id`, creating it on first start.
///
/// TODO(CRANE-US-0002): move into the store once it exists.
pub fn load_or_create_instance_id(data: &Path) -> anyhow::Result<String> {
    let path = data.join("instance-id");
    match std::fs::read_to_string(&path) {
        Ok(s) if !s.trim().is_empty() => Ok(s.trim().to_owned()),
        _ => {
            std::fs::create_dir_all(data)
                .with_context(|| format!("creating data directory {}", data.display()))?;
            let id = uuid::Uuid::new_v4().to_string();
            std::fs::write(&path, &id).with_context(|| format!("writing {}", path.display()))?;
            Ok(id)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instance_id_is_stable_across_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let a = load_or_create_instance_id(dir.path()).unwrap();
        let b = load_or_create_instance_id(dir.path()).unwrap();
        assert_eq!(a, b);
        assert_eq!(a.len(), 36);
    }
}
