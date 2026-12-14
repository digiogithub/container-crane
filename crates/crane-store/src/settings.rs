//! Key/value settings stored as JSON.

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::{Result, Store};

impl Store {
    /// Reads a setting; `None` when unset.
    pub async fn setting<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        let row: Option<(String,)> =
            sqlx::query_as("SELECT value FROM settings WHERE key = ?").bind(key).fetch_optional(&self.pool).await?;
        Ok(match row {
            Some((v,)) => Some(serde_json::from_str(&v)?),
            None => None,
        })
    }

    /// Writes (inserts or replaces) a setting.
    pub async fn set_setting<T: Serialize>(&self, key: &str, value: &T) -> Result<()> {
        let v = serde_json::to_string(value)?;
        sqlx::query(
            "INSERT INTO settings (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )
        .bind(key)
        .bind(v)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::Store;

    #[tokio::test]
    async fn settings_round_trip() {
        let s = Store::in_memory().await.unwrap();
        assert_eq!(s.setting::<String>("instance_id").await.unwrap(), None);
        s.set_setting("instance_id", &"abc").await.unwrap();
        s.set_setting("instance_id", &"def").await.unwrap();
        assert_eq!(s.setting::<String>("instance_id").await.unwrap().as_deref(), Some("def"));
    }
}
