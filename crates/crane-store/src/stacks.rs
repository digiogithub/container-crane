//! Stacks.

use serde::{Deserialize, Serialize};

use crate::{Result, Store, StoreError, conflict_or};

/// A `{name, value}` environment variable (compatible shape).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvVar {
    pub name: String,
    #[serde(default)]
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackRecord {
    pub id: i64,
    pub name: String,
    pub stack_type: i64,
    pub environment_id: i64,
    pub entry_point: String,
    pub env: Vec<EnvVar>,
    pub status: i64,
    pub status_message: String,
    pub namespace: Option<String>,
    pub swarm_id: Option<String>,
    pub created_by: String,
    pub created_at: i64,
    pub updated_by: String,
    pub updated_at: i64,
    /// Repository settings of git-backed stacks.
    pub git: Option<GitConfig>,
    /// Webhook UUID that redeploys the stack.
    pub webhook: Option<String>,
}

/// Git settings of a stack (stored as JSON; the password lives in `secrets`).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GitConfig {
    pub url: String,
    /// Full reference (`refs/heads/main`), empty for the remote's default branch.
    #[serde(default)]
    pub reference: String,
    /// Path of the compose file or manifest inside the repository.
    pub config_file_path: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password_secret: Option<i64>,
    #[serde(default)]
    pub skip_tls_verify: bool,
    /// Commit currently deployed.
    #[serde(default)]
    pub commit: String,
    /// Poll interval in seconds (`None`: no polling).
    #[serde(default)]
    pub auto_update_interval: Option<u64>,
    /// Interval as the client wrote it (`5m`), echoed back.
    #[serde(default)]
    pub auto_update_interval_text: String,
    #[serde(default)]
    pub force_pull_image: bool,
}

/// Input for [`Store::create_stack`].
#[derive(Debug, Clone)]
pub struct NewStack {
    pub id: Option<i64>,
    pub name: String,
    pub stack_type: i64,
    pub environment_id: i64,
    pub entry_point: String,
    pub env: Vec<EnvVar>,
    pub namespace: Option<String>,
    pub swarm_id: Option<String>,
    pub created_by: String,
}

type Row = (
    i64,
    String,
    i64,
    i64,
    String,
    String,
    i64,
    String,
    Option<String>,
    Option<String>,
    String,
    i64,
    String,
    i64,
    Option<String>,
    Option<String>,
);

fn from_row(r: Row) -> Result<StackRecord> {
    Ok(StackRecord {
        id: r.0,
        name: r.1,
        stack_type: r.2,
        environment_id: r.3,
        entry_point: r.4,
        env: serde_json::from_str(&r.5)?,
        status: r.6,
        status_message: r.7,
        namespace: r.8,
        swarm_id: r.9,
        created_by: r.10,
        created_at: r.11,
        updated_by: r.12,
        updated_at: r.13,
        git: r.14.as_deref().map(serde_json::from_str).transpose()?,
        webhook: r.15,
    })
}

impl Store {
    pub async fn create_stack(&self, s: NewStack) -> Result<StackRecord> {
        let row: Row = sqlx::query_as(
            "INSERT INTO stacks (id, name, stack_type, environment_id, entry_point, env, namespace, swarm_id, created_by) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING id, name, stack_type, environment_id, entry_point, env, status, \
             status_message, namespace, swarm_id, created_by, created_at, updated_by, updated_at, git, webhook",
        )
        .bind(s.id)
        .bind(&s.name)
        .bind(s.stack_type)
        .bind(s.environment_id)
        .bind(&s.entry_point)
        .bind(serde_json::to_string(&s.env)?)
        .bind(&s.namespace)
        .bind(&s.swarm_id)
        .bind(&s.created_by)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| conflict_or(e, "a stack with this name already exists in this environment"))?;
        from_row(row)
    }

    pub async fn stacks(&self) -> Result<Vec<StackRecord>> {
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT id, name, stack_type, environment_id, entry_point, env, status, status_message, namespace, swarm_id, \
             created_by, created_at, updated_by, updated_at, git, webhook FROM stacks ORDER BY id",
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(from_row).collect()
    }

    pub async fn stack(&self, id: i64) -> Result<StackRecord> {
        let row: Option<Row> = sqlx::query_as(
            "SELECT id, name, stack_type, environment_id, entry_point, env, status, status_message, namespace, swarm_id, \
             created_by, created_at, updated_by, updated_at, git, webhook FROM stacks WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        from_row(row.ok_or(StoreError::NotFound)?)
    }

    pub async fn set_stack_status(&self, id: i64, status: i64, message: &str) -> Result<()> {
        sqlx::query("UPDATE stacks SET status = ?, status_message = ? WHERE id = ?")
            .bind(status)
            .bind(message)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn update_stack_env(&self, id: i64, env: &[EnvVar], updated_by: &str) -> Result<()> {
        let r = sqlx::query("UPDATE stacks SET env = ?, updated_by = ?, updated_at = unixepoch() WHERE id = ?")
            .bind(serde_json::to_string(env)?)
            .bind(updated_by)
            .bind(id)
            .execute(&self.pool)
            .await?;
        if r.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    /// Sets (or clears) the git settings and webhook of a stack.
    pub async fn set_stack_git(&self, id: i64, git: Option<&GitConfig>, webhook: Option<&str>) -> Result<()> {
        let r = sqlx::query("UPDATE stacks SET git = ?, webhook = ? WHERE id = ?")
            .bind(git.map(serde_json::to_string).transpose()?)
            .bind(webhook)
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(|e| conflict_or(e, "webhook already in use"))?;
        if r.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    /// Moves a stack to another environment and/or name (409 when the target already has
    /// a stack with that name).
    pub async fn move_stack(&self, id: i64, environment_id: i64, name: &str, swarm_id: Option<&str>) -> Result<()> {
        let r = sqlx::query("UPDATE stacks SET environment_id = ?, name = ?, swarm_id = ? WHERE id = ?")
            .bind(environment_id)
            .bind(name)
            .bind(swarm_id)
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(|e| conflict_or(e, "a stack with this name already exists on the environment"))?;
        if r.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub async fn stack_by_webhook(&self, webhook: &str) -> Result<StackRecord> {
        let row: Option<Row> = sqlx::query_as(
            "SELECT id, name, stack_type, environment_id, entry_point, env, status, status_message, namespace, swarm_id, \
             created_by, created_at, updated_by, updated_at, git, webhook FROM stacks WHERE webhook = ?",
        )
        .bind(webhook)
        .fetch_optional(&self.pool)
        .await?;
        from_row(row.ok_or(StoreError::NotFound)?)
    }

    pub async fn delete_stack(&self, id: i64) -> Result<()> {
        let r = sqlx::query("DELETE FROM stacks WHERE id = ?").bind(id).execute(&self.pool).await?;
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
    async fn stack_lifecycle() {
        let s = Store::in_memory().await.unwrap();
        let e = s
            .create_environment(NewEnvironment {
                id: None,
                name: "d".into(),
                kind: EnvironmentKind::Docker,
                url: "unix:///x".into(),
                public_url: None,
                group_id: 1,
                tag_ids: vec![],
            })
            .await
            .unwrap();
        let new = NewStack {
            id: None,
            name: "web".into(),
            stack_type: 2,
            environment_id: e.id,
            entry_point: "docker-compose.yml".into(),
            env: vec![EnvVar { name: "A".into(), value: "1".into() }],
            namespace: None,
            swarm_id: None,
            created_by: "admin".into(),
        };
        let st = s.create_stack(new.clone()).await.unwrap();
        assert_eq!(st.status, 3);
        assert!(matches!(s.create_stack(new).await, Err(StoreError::Conflict(_))));
        s.set_stack_status(st.id, 1, "").await.unwrap();
        s.update_stack_env(st.id, &[], "bob").await.unwrap();
        let got = s.stack(st.id).await.unwrap();
        assert_eq!((got.status, got.env.len(), got.updated_by.as_str()), (1, 0, "bob"));
        assert!(got.updated_at > 0);
        let git = GitConfig {
            url: "https://example.com/r.git".into(),
            reference: "refs/heads/main".into(),
            config_file_path: "compose.yml".into(),
            username: String::new(),
            password_secret: None,
            skip_tls_verify: false,
            commit: "abc".into(),
            auto_update_interval: Some(300),
            auto_update_interval_text: "5m".into(),
            force_pull_image: false,
        };
        s.set_stack_git(st.id, Some(&git), Some("hook-1")).await.unwrap();
        let got = s.stack_by_webhook("hook-1").await.unwrap();
        assert_eq!(got.git.as_ref(), Some(&git));
        assert!(matches!(s.stack_by_webhook("nope").await, Err(StoreError::NotFound)));
        s.delete_stack(st.id).await.unwrap();
        assert!(s.stacks().await.unwrap().is_empty());
    }
}
