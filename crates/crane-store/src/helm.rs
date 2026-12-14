//! Users' Helm chart repositories.

use crate::{Result, Store, StoreError, conflict_or};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelmRepository {
    pub id: i64,
    pub user_id: i64,
    pub url: String,
}

impl Store {
    pub async fn helm_repositories(&self, user_id: i64) -> Result<Vec<HelmRepository>> {
        let rows: Vec<(i64, i64, String)> =
            sqlx::query_as("SELECT id, user_id, url FROM helm_user_repositories WHERE user_id = ? ORDER BY id")
                .bind(user_id)
                .fetch_all(&self.pool)
                .await?;
        Ok(rows.into_iter().map(|(id, user_id, url)| HelmRepository { id, user_id, url }).collect())
    }

    pub async fn add_helm_repository(&self, user_id: i64, url: &str) -> Result<HelmRepository> {
        let (id,): (i64,) =
            sqlx::query_as("INSERT INTO helm_user_repositories (user_id, url) VALUES (?, ?) RETURNING id")
                .bind(user_id)
                .bind(url)
                .fetch_one(&self.pool)
                .await
                .map_err(|e| conflict_or(e, "helm repository"))?;
        Ok(HelmRepository { id, user_id, url: url.to_owned() })
    }

    pub async fn delete_helm_repository(&self, user_id: i64, id: i64) -> Result<()> {
        let done = sqlx::query("DELETE FROM helm_user_repositories WHERE id = ? AND user_id = ?")
            .bind(id)
            .bind(user_id)
            .execute(&self.pool)
            .await?;
        if done.rows_affected() == 0 { Err(StoreError::NotFound) } else { Ok(()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NewUser;
    use crane_core::model::GlobalRole;

    #[tokio::test]
    async fn per_user() {
        let s = Store::in_memory().await.unwrap();
        let u = s
            .create_user(NewUser { id: None, username: "u".into(), password_hash: None, role: GlobalRole::User })
            .await
            .unwrap();
        let r = s.add_helm_repository(u.id, "https://charts.example").await.unwrap();
        assert!(matches!(s.add_helm_repository(u.id, "https://charts.example").await, Err(StoreError::Conflict(_))));
        assert_eq!(s.helm_repositories(u.id).await.unwrap(), vec![r.clone()]);
        assert!(matches!(s.delete_helm_repository(u.id + 1, r.id).await, Err(StoreError::NotFound)));
        s.delete_helm_repository(u.id, r.id).await.unwrap();
        assert!(s.helm_repositories(u.id).await.unwrap().is_empty());
    }
}
