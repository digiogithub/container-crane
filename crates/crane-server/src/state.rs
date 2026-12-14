//! Shared application state.

use std::sync::Arc;
use std::time::Instant;

use anyhow::Context;
use crane_store::Store;
use crane_store::crypto::SecretBox;

use crate::config::Config;

/// State shared by every handler.
#[derive(Debug, Clone)]
pub struct AppState {
    inner: Arc<Inner>,
}

#[derive(Debug)]
struct Inner {
    config: Config,
    store: Store,
    secrets: SecretBox,
    instance_id: String,
    started: Instant,
}

impl AppState {
    pub fn new(config: Config, store: Store, secrets: SecretBox, instance_id: String) -> Self {
        Self { inner: Arc::new(Inner { config, store, secrets, instance_id, started: Instant::now() }) }
    }

    /// Opens the data directory: database (with migrations), secret key, instance id.
    pub async fn open(config: Config) -> anyhow::Result<Self> {
        let data = &config.data;
        std::fs::create_dir_all(data).with_context(|| format!("creating data directory {}", data.display()))?;
        let store = Store::open(&data.join("crane.db")).await.context("opening database")?;
        let key_path = config.secret_key_file.clone().unwrap_or_else(|| data.join("secret.key"));
        let secrets = SecretBox::load_or_create(&key_path)
            .with_context(|| format!("loading secret key {}", key_path.display()))?;
        let instance_id = instance_id(&store).await?;
        Ok(Self::new(config, store, secrets, instance_id))
    }

    pub fn config(&self) -> &Config {
        &self.inner.config
    }

    pub fn store(&self) -> &Store {
        &self.inner.store
    }

    pub fn secrets(&self) -> &SecretBox {
        &self.inner.secrets
    }

    pub fn instance_id(&self) -> &str {
        &self.inner.instance_id
    }

    pub fn uptime_secs(&self) -> u64 {
        self.inner.started.elapsed().as_secs()
    }
}

/// Reads the instance id from the settings, creating it on first start.
async fn instance_id(store: &Store) -> anyhow::Result<String> {
    if let Some(id) = store.setting::<String>("instance_id").await? {
        return Ok(id);
    }
    let id = uuid::Uuid::new_v4().to_string();
    store.set_setting("instance_id", &id).await?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[tokio::test]
    async fn open_is_idempotent_and_keeps_instance_id() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = Config::parse_from(["container-crane", "--data", dir.path().to_str().unwrap()]);
        let a = AppState::open(cfg.clone()).await.unwrap();
        let id = a.instance_id().to_owned();
        drop(a);
        let b = AppState::open(cfg).await.unwrap();
        assert_eq!(b.instance_id(), id);
        assert!(dir.path().join("crane.db").exists());
        assert!(dir.path().join("secret.key").exists());
    }
}
