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

    /// Sets the top-level keys of `patch` in an environment's configuration in one
    /// statement (no read-modify-write race with other writers); `null` removes a key.
    pub async fn merge_environment_config(
        &self,
        id: EnvironmentId,
        patch: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<()> {
        let r = sqlx::query("UPDATE environments SET config = json_patch(config, ?) WHERE id = ?")
            .bind(serde_json::to_string(patch)?)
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
        let patch = serde_json::json!({"agent_version": "2.27.9", "kubeconfig_secret": null});
        s.merge_environment_config(e.id, patch.as_object().unwrap()).await.unwrap();
        assert_eq!(s.environment_config(e.id).await.unwrap(), serde_json::json!({"agent_version": "2.27.9"}));
        assert!(s.merge_environment_config(999, patch.as_object().unwrap()).await.is_err());
    }
}

#[cfg(test)]
mod rekey_tests {
    use crate::Store;
    use crate::crypto::SecretBox;

    #[tokio::test]
    async fn rekey_and_backup() {
        let (a, b) = (SecretBox::new(&[1u8; 32]).unwrap(), SecretBox::new(&[2u8; 32]).unwrap());
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open(&dir.path().join("src.db")).await.unwrap();
        let id = s.put_secret("x", &a.encrypt(b"pw").unwrap()).await.unwrap();
        s.set_setting("jwt_key", &"k").await.unwrap();
        assert_eq!(s.rekey(&a, &b).await.unwrap(), 1);
        assert_eq!(b.decrypt(&s.secret(id).await.unwrap()).unwrap(), b"pw");
        assert_eq!(s.setting::<String>("jwt_key").await.unwrap(), None);
        assert!(s.rekey(&a, &b).await.is_err(), "wrong old key is refused");
        s.backup_into(&dir.path().join("copy.db")).await.unwrap();
        let copy = Store::open(&dir.path().join("copy.db")).await.unwrap();
        assert!(copy.secret(id).await.is_ok());
    }
}
