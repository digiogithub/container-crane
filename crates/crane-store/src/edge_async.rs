//! Async edge agents: queued commands and the Docker snapshot baseline (ADR 0010).

use crate::{Result, Store};

/// A command waiting for an async edge agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EdgeCommand {
    pub id: i64,
    pub environment_id: i64,
    /// Agent command type (`container`, `image`, `volume`, ...).
    pub kind: String,
    pub op: String,
    /// JSON payload.
    pub value: String,
    pub created_ns: i64,
}

type Row = (i64, i64, String, String, String, i64);

fn from_row(r: Row) -> EdgeCommand {
    EdgeCommand { id: r.0, environment_id: r.1, kind: r.2, op: r.3, value: r.4, created_ns: r.5 }
}

impl Store {
    /// Queues a command; its timestamp is `now_ns`, or just after the newest queued one.
    pub async fn queue_edge_command(
        &self,
        env: i64,
        kind: &str,
        op: &str,
        value: &str,
        now_ns: i64,
    ) -> Result<EdgeCommand> {
        let row: Row = sqlx::query_as(
            "INSERT INTO edge_async_commands (environment_id, kind, op, value, created_ns) \
             VALUES (?1, ?2, ?3, ?4, MAX(?5, COALESCE((SELECT MAX(created_ns) FROM edge_async_commands \
             WHERE environment_id = ?1), 0) + 1)) \
             RETURNING id, environment_id, kind, op, value, created_ns",
        )
        .bind(env)
        .bind(kind)
        .bind(op)
        .bind(value)
        .bind(now_ns)
        .fetch_one(&self.pool)
        .await?;
        Ok(from_row(row))
    }

    /// Drops the commands the agent acknowledged (timestamp up to `through_ns`) and
    /// returns the rest, oldest first (at most `limit`).
    pub async fn pending_edge_commands(&self, env: i64, through_ns: i64, limit: i64) -> Result<Vec<EdgeCommand>> {
        sqlx::query("DELETE FROM edge_async_commands WHERE environment_id = ? AND created_ns <= ?")
            .bind(env)
            .bind(through_ns)
            .execute(&self.pool)
            .await?;
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT id, environment_id, kind, op, value, created_ns FROM edge_async_commands \
             WHERE environment_id = ? ORDER BY created_ns LIMIT ?",
        )
        .bind(env)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(from_row).collect())
    }

    pub async fn count_edge_commands(&self, env: i64) -> Result<i64> {
        let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM edge_async_commands WHERE environment_id = ?")
            .bind(env)
            .fetch_one(&self.pool)
            .await?;
        Ok(n)
    }

    /// Stores a new baseline (`current` = `baseline` when it is a full snapshot).
    pub async fn put_edge_snapshot(&self, env: i64, baseline: &str, current: &str, now: i64) -> Result<()> {
        sqlx::query(
            "INSERT INTO edge_async_snapshots (environment_id, baseline, current, updated_at) VALUES (?, ?, ?, ?) \
             ON CONFLICT(environment_id) DO UPDATE SET baseline = excluded.baseline, current = excluded.current, \
             updated_at = excluded.updated_at",
        )
        .bind(env)
        .bind(baseline)
        .bind(current)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Replaces the current snapshot, keeping the baseline.
    pub async fn set_edge_current(&self, env: i64, current: &str, now: i64) -> Result<()> {
        sqlx::query("UPDATE edge_async_snapshots SET current = ?, updated_at = ? WHERE environment_id = ?")
            .bind(current)
            .bind(now)
            .bind(env)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// `(baseline, current)` of an environment's async snapshot.
    pub async fn edge_snapshot(&self, env: i64) -> Result<Option<(String, String)>> {
        Ok(sqlx::query_as("SELECT baseline, current FROM edge_async_snapshots WHERE environment_id = ?")
            .bind(env)
            .fetch_optional(&self.pool)
            .await?)
    }

    /// Forgets an environment's queue and snapshot (de-association).
    pub async fn clear_edge_async(&self, env: i64) -> Result<()> {
        sqlx::query("DELETE FROM edge_async_commands WHERE environment_id = ?").bind(env).execute(&self.pool).await?;
        sqlx::query("DELETE FROM edge_async_snapshots WHERE environment_id = ?").bind(env).execute(&self.pool).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crane_core::model::EnvironmentKind;

    #[tokio::test]
    async fn queue_orders_and_acknowledges() {
        let s = Store::in_memory().await.unwrap();
        let env = s
            .create_environment(crate::NewEnvironment {
                id: None,
                name: "e".into(),
                kind: EnvironmentKind::DockerEdgeAgent,
                url: "http://x".into(),
                public_url: None,
                group_id: 1,
                tag_ids: vec![],
            })
            .await
            .unwrap()
            .id;
        let a = s.queue_edge_command(env, "container", "", "{}", 100).await.unwrap();
        let b = s.queue_edge_command(env, "image", "", "{}", 50).await.unwrap();
        assert_eq!((a.created_ns, b.created_ns), (100, 101), "strictly increasing even if the clock goes back");
        assert_eq!(s.pending_edge_commands(env, 0, 10).await.unwrap().len(), 2);
        let rest = s.pending_edge_commands(env, 100, 10).await.unwrap();
        assert_eq!(rest.iter().map(|c| c.kind.as_str()).collect::<Vec<_>>(), ["image"]);
        assert_eq!(s.count_edge_commands(env).await.unwrap(), 1);
        s.put_edge_snapshot(env, "{\"a\":1}", "{\"a\":1}", 1).await.unwrap();
        s.set_edge_current(env, "{\"a\":2}", 2).await.unwrap();
        assert_eq!(s.edge_snapshot(env).await.unwrap(), Some(("{\"a\":1}".into(), "{\"a\":2}".into())));
        s.clear_edge_async(env).await.unwrap();
        assert_eq!((s.count_edge_commands(env).await.unwrap(), s.edge_snapshot(env).await.unwrap()), (0, None));
    }
}
