//! Persistence layer: embedded SQLite database (ADR 0002), migrations, repositories and
//! encryption of secrets at rest.

mod activity;
mod apikeys;
pub mod crypto;
mod edge_async;
mod environments;
mod gitops;
mod groups;
mod helm;
mod import;
mod mcp;
mod namespaces;
mod notifications;
mod ownership;
mod projects;
mod rbac;
mod registries;
mod secrets;
mod settings;
mod snapshots;
mod sso;
mod stacks;
mod teams;
mod templates;
mod users;
mod webhooks;

use std::path::Path;
use std::str::FromStr;

use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};

pub use activity::{ActivityEntry, AuthLogEntry, LogFilter, MAX_PAGE as LOG_MAX_PAGE, NewActivity};
pub use apikeys::ApiKeyRecord;
pub use edge_async::EdgeCommand;
pub use environments::NewEnvironment;
pub use gitops::GitSource;
pub use groups::{EnvironmentUpdate, GroupRecord, TagRecord};
pub use helm::HelmRepository;
pub use mcp::{McpGrant, McpGrantKind};
pub use namespaces::NamespaceAccess;
pub use notifications::{
    NOTIFICATION_KEEP_MAX, NOTIFICATION_RETENTION_SECS, NewNotification, NewNotificationChannel, Notification,
    NotificationChannel, NotificationFilter, NotificationLevel, NotificationScope,
};
pub use projects::{Project, ProjectLink, ProjectResource};
pub use registries::{NewRegistry, RegistryAccess, RegistryRecord};
pub use snapshots::Snapshot;
pub use sso::{SsoDomainRule, SsoIdentity, SsoPending};
pub use stacks::{EnvVar, GitConfig, NewStack, StackRecord};
pub use teams::{Membership, TeamRecord};
pub use templates::{CustomTemplateRecord, NewCustomTemplate};
pub use users::{NewUser, UserRecord};
pub use webhooks::Webhook;

/// Store errors.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("not found")]
    NotFound,
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("invalid data: {0}")]
    Invalid(String),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    #[error(transparent)]
    Migrate(#[from] sqlx::migrate::MigrateError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// Handle to the database. Cheap to clone.
#[derive(Debug, Clone)]
pub struct Store {
    pool: SqlitePool,
}

impl Store {
    /// Opens (creating if needed) the database file and applies pending migrations.
    pub async fn open(path: &Path) -> Result<Self> {
        let opts = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .foreign_keys(true)
            .busy_timeout(std::time::Duration::from_secs(5));
        let pool = SqlitePoolOptions::new().max_connections(8).connect_with(opts).await?;
        Self::migrate(pool).await
    }

    /// Opens a private in-memory database (tests).
    pub async fn in_memory() -> Result<Self> {
        let opts = SqliteConnectOptions::from_str("sqlite::memory:")?.foreign_keys(true);
        // A single connection: each in-memory connection is its own database.
        let pool = SqlitePoolOptions::new().max_connections(1).connect_with(opts).await?;
        Self::migrate(pool).await
    }

    async fn migrate(pool: SqlitePool) -> Result<Self> {
        sqlx::migrate!("./migrations").run(&pool).await?;
        Ok(Self { pool })
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Writes a consistent copy of the database to `path` (which must not exist).
    pub async fn backup_into(&self, path: &Path) -> Result<()> {
        let p = path.to_str().ok_or_else(|| StoreError::Invalid("backup path is not UTF-8".into()))?;
        sqlx::query("VACUUM INTO ?").bind(p).execute(&self.pool).await?;
        Ok(())
    }

    /// Closes every connection (checkpointing the WAL).
    pub async fn close(&self) {
        self.pool.close().await;
    }

    /// Re-encrypts every stored secret from `old` to `new` and drops the session
    /// signing key (a new one is generated). Used when restoring a backup taken with
    /// another instance key.
    pub async fn rekey(&self, old: &crypto::SecretBox, new: &crypto::SecretBox) -> Result<usize> {
        let mut tx = self.pool.begin().await?;
        let rows: Vec<(i64, Vec<u8>)> =
            sqlx::query_as("SELECT id, ciphertext FROM secrets").fetch_all(&mut *tx).await?;
        for (id, ct) in &rows {
            let plain = old.decrypt(ct).map_err(|e| StoreError::Invalid(format!("secret {id}: {e}")))?;
            let ct = new.encrypt(&plain).map_err(|e| StoreError::Invalid(e.to_string()))?;
            sqlx::query("UPDATE secrets SET ciphertext = ? WHERE id = ?").bind(ct).bind(id).execute(&mut *tx).await?;
        }
        sqlx::query("DELETE FROM settings WHERE key = 'jwt_key'").execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(rows.len())
    }
}

fn conflict_or(e: sqlx::Error, what: &str) -> StoreError {
    match &e {
        sqlx::Error::Database(db) if db.is_unique_violation() => StoreError::Conflict(what.to_owned()),
        _ => StoreError::Database(e),
    }
}
