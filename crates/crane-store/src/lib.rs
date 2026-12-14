//! Persistence layer: embedded SQLite database (ADR 0002), migrations, repositories and
//! encryption of secrets at rest.

mod activity;
mod apikeys;
pub mod crypto;
mod environments;
mod groups;
mod import;
mod namespaces;
mod ownership;
mod rbac;
mod registries;
mod secrets;
mod settings;
mod snapshots;
mod sso;
mod stacks;
mod teams;
mod users;

use std::path::Path;
use std::str::FromStr;

use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};

pub use activity::{ActivityEntry, NewActivity};
pub use apikeys::ApiKeyRecord;
pub use environments::NewEnvironment;
pub use groups::{EnvironmentUpdate, GroupRecord, TagRecord};
pub use namespaces::NamespaceAccess;
pub use registries::{NewRegistry, RegistryRecord};
pub use snapshots::Snapshot;
pub use sso::SsoIdentity;
pub use stacks::{EnvVar, GitConfig, NewStack, StackRecord};
pub use teams::{Membership, TeamRecord};
pub use users::{NewUser, UserRecord};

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
}

fn conflict_or(e: sqlx::Error, what: &str) -> StoreError {
    match &e {
        sqlx::Error::Database(db) if db.is_unique_violation() => StoreError::Conflict(what.to_owned()),
        _ => StoreError::Database(e),
    }
}
