//! Activity log (who changed what, ADR 0007).

use serde::Serialize;

use crate::{Result, Store};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ActivityEntry {
    pub id: i64,
    pub ts: i64,
    pub user_id: Option<i64>,
    pub username: String,
    pub action: String,
    pub target: String,
    pub environment_id: Option<i64>,
    pub result: String,
}

/// Input for [`Store::log_activity`].
#[derive(Debug, Clone)]
pub struct NewActivity {
    pub user_id: Option<i64>,
    pub username: String,
    pub action: String,
    pub target: String,
    pub environment_id: Option<i64>,
    pub result: String,
}

type Row = (i64, i64, Option<i64>, String, String, String, Option<i64>, String);

impl Store {
    pub async fn log_activity(&self, a: NewActivity) -> Result<()> {
        sqlx::query(
            "INSERT INTO activity_log (user_id, username, action, target, environment_id, result) VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(a.user_id)
        .bind(&a.username)
        .bind(&a.action)
        .bind(&a.target)
        .bind(a.environment_id)
        .bind(&a.result)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Newest first. `before` pages backwards by id.
    pub async fn activity(&self, before: Option<i64>, limit: i64) -> Result<Vec<ActivityEntry>> {
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT id, ts, user_id, username, action, target, environment_id, result FROM activity_log \
             WHERE id < ? ORDER BY id DESC LIMIT ?",
        )
        .bind(before.unwrap_or(i64::MAX))
        .bind(limit.clamp(1, 1000))
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| ActivityEntry {
                id: r.0,
                ts: r.1,
                user_id: r.2,
                username: r.3,
                action: r.4,
                target: r.5,
                environment_id: r.6,
                result: r.7,
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn log_and_page() {
        let s = Store::in_memory().await.unwrap();
        for i in 0..5 {
            s.log_activity(NewActivity {
                user_id: Some(1),
                username: "admin".into(),
                action: "POST".into(),
                target: format!("/api/x/{i}"),
                environment_id: None,
                result: "200".into(),
            })
            .await
            .unwrap();
        }
        let first = s.activity(None, 2).await.unwrap();
        assert_eq!(first.iter().map(|e| e.target.as_str()).collect::<Vec<_>>(), ["/api/x/4", "/api/x/3"]);
        let next = s.activity(Some(first[1].id), 10).await.unwrap();
        assert_eq!(next.len(), 3);
    }
}
