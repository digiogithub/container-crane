//! API keys (stored as digests) and authentication log.

use crane_core::model::UserId;

use crate::{Result, Store, StoreError, conflict_or};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiKeyRecord {
    pub id: i64,
    pub user_id: UserId,
    pub description: String,
    pub prefix: String,
    pub digest: String,
    pub created_at: i64,
    pub last_used: Option<i64>,
}

type Row = (i64, i64, String, String, String, i64, Option<i64>);

fn from_row((id, user_id, description, prefix, digest, created_at, last_used): Row) -> ApiKeyRecord {
    ApiKeyRecord { id, user_id, description, prefix, digest, created_at, last_used }
}

impl Store {
    pub async fn create_api_key(
        &self,
        user_id: UserId,
        description: &str,
        prefix: &str,
        digest: &str,
    ) -> Result<ApiKeyRecord> {
        let row: Row = sqlx::query_as(
            "INSERT INTO api_keys (user_id, description, prefix, digest) VALUES (?, ?, ?, ?) \
             RETURNING id, user_id, description, prefix, digest, created_at, last_used",
        )
        .bind(user_id)
        .bind(description)
        .bind(prefix)
        .bind(digest)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| conflict_or(e, "api key digest already exists"))?;
        Ok(from_row(row))
    }

    pub async fn api_keys_of(&self, user_id: UserId) -> Result<Vec<ApiKeyRecord>> {
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT id, user_id, description, prefix, digest, created_at, last_used FROM api_keys WHERE user_id = ? ORDER BY id",
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(from_row).collect())
    }

    /// Looks a key up by digest and records its use.
    pub async fn use_api_key(&self, digest: &str) -> Result<ApiKeyRecord> {
        let row: Option<Row> = sqlx::query_as(
            "UPDATE api_keys SET last_used = unixepoch() WHERE digest = ? \
             RETURNING id, user_id, description, prefix, digest, created_at, last_used",
        )
        .bind(digest)
        .fetch_optional(&self.pool)
        .await?;
        row.map(from_row).ok_or(StoreError::NotFound)
    }

    pub async fn delete_api_key(&self, user_id: UserId, id: i64) -> Result<()> {
        let r = sqlx::query("DELETE FROM api_keys WHERE id = ? AND user_id = ?")
            .bind(id)
            .bind(user_id)
            .execute(&self.pool)
            .await?;
        if r.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub async fn teams_of(&self, user_id: UserId) -> Result<Vec<i64>> {
        let rows: Vec<(i64,)> = sqlx::query_as("SELECT team_id FROM team_members WHERE user_id = ? ORDER BY team_id")
            .bind(user_id)
            .fetch_all(&self.pool)
            .await?;
        Ok(rows.into_iter().map(|r| r.0).collect())
    }

    pub async fn log_auth(
        &self,
        username: &str,
        origin: &str,
        method: &str,
        success: bool,
        reason: &str,
    ) -> Result<()> {
        sqlx::query("INSERT INTO auth_log (username, origin, method, result, reason) VALUES (?, ?, ?, ?, ?)")
            .bind(username)
            .bind(origin)
            .bind(method)
            .bind(if success { "success" } else { "failure" })
            .bind(reason)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn count_auth_log(&self) -> Result<i64> {
        let n: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM auth_log").fetch_one(&self.pool).await?;
        Ok(n.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NewUser;
    use crane_core::model::GlobalRole;

    #[tokio::test]
    async fn key_lifecycle() {
        let s = Store::in_memory().await.unwrap();
        let u = s
            .create_user(NewUser { id: None, username: "a".into(), password_hash: None, role: GlobalRole::User })
            .await
            .unwrap();
        let k = s.create_api_key(u.id, "ci", "ccr_abc", "d1").await.unwrap();
        assert_eq!(k.last_used, None);
        let used = s.use_api_key("d1").await.unwrap();
        assert!(used.last_used.is_some());
        assert!(matches!(s.use_api_key("nope").await, Err(StoreError::NotFound)));
        assert_eq!(s.api_keys_of(u.id).await.unwrap().len(), 1);
        assert!(matches!(s.delete_api_key(u.id + 1, k.id).await, Err(StoreError::NotFound)));
        s.delete_api_key(u.id, k.id).await.unwrap();
        assert!(s.api_keys_of(u.id).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn auth_log_records() {
        let s = Store::in_memory().await.unwrap();
        s.log_auth("bob", "127.0.0.1", "password", false, "bad password").await.unwrap();
        assert_eq!(s.count_auth_log().await.unwrap(), 1);
    }
}
