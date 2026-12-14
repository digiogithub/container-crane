//! Latest environment snapshots.

use crane_core::model::EnvironmentId;

use crate::{Result, Store};

#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub environment_id: EnvironmentId,
    /// 1 up, 2 down.
    pub status: i64,
    pub taken_at: i64,
    pub data: serde_json::Value,
    pub error: String,
}

impl Store {
    /// Stores the latest snapshot. Returns true when it replaced one with another
    /// status (an up/down transition); concurrent writers see one transition only.
    pub async fn put_snapshot(&self, s: &Snapshot) -> Result<bool> {
        let data = serde_json::to_string(&s.data)?;
        let changed = sqlx::query(
            "UPDATE environment_snapshots SET status = ?1, taken_at = ?2, data = ?3, error = ?4 \
             WHERE environment_id = ?5 AND status <> ?1",
        )
        .bind(s.status)
        .bind(s.taken_at)
        .bind(&data)
        .bind(&s.error)
        .bind(s.environment_id)
        .execute(&self.pool)
        .await?;
        if changed.rows_affected() > 0 {
            return Ok(true);
        }
        sqlx::query(
            "INSERT INTO environment_snapshots (environment_id, status, taken_at, data, error) VALUES (?, ?, ?, ?, ?) \
             ON CONFLICT(environment_id) DO UPDATE SET status = excluded.status, taken_at = excluded.taken_at, \
             data = excluded.data, error = excluded.error",
        )
        .bind(s.environment_id)
        .bind(s.status)
        .bind(s.taken_at)
        .bind(&data)
        .bind(&s.error)
        .execute(&self.pool)
        .await?;
        Ok(false)
    }

    pub async fn snapshots(&self) -> Result<Vec<Snapshot>> {
        let rows: Vec<(i64, i64, i64, String, String)> = sqlx::query_as(
            "SELECT environment_id, status, taken_at, data, error FROM environment_snapshots ORDER BY environment_id",
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|(environment_id, status, taken_at, data, error)| {
                Ok(Snapshot { environment_id, status, taken_at, data: serde_json::from_str(&data)?, error })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NewEnvironment;
    use crane_core::model::EnvironmentKind;

    #[tokio::test]
    async fn upsert_and_cascade() {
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
        let mut snap = Snapshot {
            environment_id: e.id,
            status: 2,
            taken_at: 1,
            data: serde_json::json!({}),
            error: "down".into(),
        };
        assert!(!s.put_snapshot(&snap).await.unwrap(), "the first snapshot is no transition");
        assert!(!s.put_snapshot(&snap).await.unwrap(), "same status");
        snap.status = 1;
        snap.error.clear();
        snap.data = serde_json::json!({"RunningContainerCount": 3});
        assert!(s.put_snapshot(&snap).await.unwrap(), "down to up");
        assert_eq!(s.snapshots().await.unwrap(), vec![snap]);
        s.delete_environment(e.id).await.unwrap();
        assert!(s.snapshots().await.unwrap().is_empty());
    }
}
