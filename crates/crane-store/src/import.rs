//! Inserts with explicit ids, used when importing another product's data store so
//! existing ids (and URLs, scripts, Terraform state that hold them) keep working.

use crate::{Result, Store, conflict_or};

impl Store {
    pub async fn import_team(&self, id: i64, name: &str) -> Result<()> {
        sqlx::query("INSERT INTO teams (id, name) VALUES (?, ?)")
            .bind(id)
            .bind(name)
            .execute(&self.pool)
            .await
            .map_err(|e| conflict_or(e, "team already exists"))?;
        Ok(())
    }

    pub async fn import_tag(&self, id: i64, name: &str) -> Result<()> {
        sqlx::query("INSERT INTO tags (id, name) VALUES (?, ?)")
            .bind(id)
            .bind(name)
            .execute(&self.pool)
            .await
            .map_err(|e| conflict_or(e, "tag already exists"))?;
        Ok(())
    }

    /// Creates or (for the built-in Unassigned group) updates a group.
    pub async fn import_group(&self, id: i64, name: &str, description: &str, tag_ids: &[i64]) -> Result<()> {
        sqlx::query(
            "INSERT INTO environment_groups (id, name, description) VALUES (?, ?, ?) \
             ON CONFLICT(id) DO UPDATE SET name = excluded.name, description = excluded.description",
        )
        .bind(id)
        .bind(name)
        .bind(description)
        .execute(&self.pool)
        .await?;
        for t in tag_ids {
            sqlx::query("INSERT OR IGNORE INTO environment_group_tags (group_id, tag_id) VALUES (?, ?)")
                .bind(id)
                .bind(t)
                .execute(&self.pool)
                .await?;
        }
        Ok(())
    }

    pub async fn import_api_key(
        &self,
        user_id: i64,
        description: &str,
        prefix: &str,
        digest: &str,
        created_at: i64,
        last_used: Option<i64>,
    ) -> Result<()> {
        sqlx::query(
            "INSERT INTO api_keys (user_id, description, prefix, digest, created_at, last_used) VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(user_id)
        .bind(description)
        .bind(prefix)
        .bind(digest)
        .bind(created_at)
        .bind(last_used)
        .execute(&self.pool)
        .await
        .map_err(|e| conflict_or(e, "API key already exists"))?;
        Ok(())
    }

    pub async fn count_users(&self) -> Result<i64> {
        let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM users").fetch_one(&self.pool).await?;
        Ok(n)
    }

    /// Sets a stack's creation metadata (imports keep the original author and date).
    pub async fn set_stack_origin(&self, id: i64, created_by: &str, created_at: i64) -> Result<()> {
        sqlx::query("UPDATE stacks SET created_by = ?, created_at = ? WHERE id = ?")
            .bind(created_by)
            .bind(created_at)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}
