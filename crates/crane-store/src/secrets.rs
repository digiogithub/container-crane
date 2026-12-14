//! Encrypted blobs and per-environment JSON configuration.

use crane_core::model::EnvironmentId;

use crate::{Result, Store, StoreError};

impl Store {
    /// Stores an already encrypted blob; returns its id.
    pub async fn put_secret(&self, purpose: &str, ciphertext: &[u8]) -> Result<i64> {
        let (id,): (i64,) = sqlx::query_as("INSERT INTO secrets (purpose, ciphertext) VALUES (?, ?) RETURNING id")
            .bind(purpose)
            .bind(ciphertext)
            .fetch_one(&self.pool)
            .await?;
        Ok(id)
    }

    pub async fn secret(&self, id: i64) -> Result<Vec<u8>> {
        let row: Option<(Vec<u8>,)> =
            sqlx::query_as("SELECT ciphertext FROM secrets WHERE id = ?").bind(id).fetch_optional(&self.pool).await?;
        Ok(row.ok_or(StoreError::NotFound)?.0)
    }

    pub async fn delete_secret(&self, id: i64) -> Result<()> {
        sqlx::query("DELETE FROM secrets WHERE id = ?").bind(id).execute(&self.pool).await?;
        Ok(())
    }

    pub async fn environment_config(&self, id: EnvironmentId) -> Result<serde_json::Value> {
        let row: Option<(String,)> =
            sqlx::query_as("SELECT config FROM environments WHERE id = ?").bind(id).fetch_optional(&self.pool).await?;
        Ok(serde_json::from_str(&row.ok_or(StoreError::NotFound)?.0)?)
    }

    pub async fn set_environment_config(&self, id: EnvironmentId, config: &serde_json::Value) -> Result<()> {
        let r = sqlx::query("UPDATE environments SET config = ? WHERE id = ?")
            .bind(serde_json::to_string(config)?)
            .bind(id)
            .execute(&self.pool)
            .await?;
        if r.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NewEnvironment;
    use crane_core::model::EnvironmentKind;

    #[tokio::test]
    async fn secrets_and_config() {
        let s = Store::in_memory().await.unwrap();
        let id = s.put_secret("kubeconfig", b"\x01\x02").await.unwrap();
        assert_eq!(s.secret(id).await.unwrap(), b"\x01\x02");
        s.delete_secret(id).await.unwrap();
        assert!(matches!(s.secret(id).await, Err(StoreError::NotFound)));
        let e = s
            .create_environment(NewEnvironment {
                id: None,
                name: "k".into(),
                kind: EnvironmentKind::KubernetesKubeconfig,
                url: "https://k:6443".into(),
                public_url: None,
                group_id: 1,
                tag_ids: vec![],
            })
            .await
            .unwrap();
        assert_eq!(s.environment_config(e.id).await.unwrap(), serde_json::json!({}));
        s.set_environment_config(e.id, &serde_json::json!({"kubeconfig_secret": 3})).await.unwrap();
        assert_eq!(s.environment_config(e.id).await.unwrap()["kubeconfig_secret"], 3);
    }
}
