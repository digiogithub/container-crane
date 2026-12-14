//! Service webhooks.

use crate::{Result, Store, StoreError, conflict_or};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Webhook {
    pub id: i64,
    pub token: String,
    pub resource_id: String,
    pub environment_id: i64,
    pub registry_id: i64,
    pub kind: i64,
}

type Row = (i64, String, String, i64, i64, i64);

fn from_row((id, token, resource_id, environment_id, registry_id, kind): Row) -> Webhook {
    Webhook { id, token, resource_id, environment_id, registry_id, kind }
}

macro_rules! select {
    ($tail:literal) => {
        concat!("SELECT id, token, resource_id, environment_id, registry_id, kind FROM webhooks ", $tail)
    };
}

impl Store {
    pub async fn webhooks(&self) -> Result<Vec<Webhook>> {
        let rows: Vec<Row> = sqlx::query_as(select!("ORDER BY id")).fetch_all(&self.pool).await?;
        Ok(rows.into_iter().map(from_row).collect())
    }

    pub async fn webhook(&self, id: i64) -> Result<Webhook> {
        let row: Option<Row> = sqlx::query_as(select!("WHERE id = ?")).bind(id).fetch_optional(&self.pool).await?;
        row.map(from_row).ok_or(StoreError::NotFound)
    }

    pub async fn webhook_by_token(&self, token: &str) -> Result<Webhook> {
        let row: Option<Row> =
            sqlx::query_as(select!("WHERE token = ?")).bind(token).fetch_optional(&self.pool).await?;
        row.map(from_row).ok_or(StoreError::NotFound)
    }

    /// Creates a webhook; `id` of the argument is ignored.
    pub async fn create_webhook(&self, w: &Webhook) -> Result<Webhook> {
        let (id,): (i64,) = sqlx::query_as(
            "INSERT INTO webhooks (token, resource_id, environment_id, registry_id, kind) VALUES (?, ?, ?, ?, ?) RETURNING id",
        )
        .bind(&w.token)
        .bind(&w.resource_id)
        .bind(w.environment_id)
        .bind(w.registry_id)
        .bind(w.kind)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| conflict_or(e, "webhook"))?;
        self.webhook(id).await
    }

    pub async fn set_webhook_registry(&self, id: i64, registry_id: i64) -> Result<Webhook> {
        let done = sqlx::query("UPDATE webhooks SET registry_id = ? WHERE id = ?")
            .bind(registry_id)
            .bind(id)
            .execute(&self.pool)
            .await?;
        if done.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        self.webhook(id).await
    }

    pub async fn delete_webhook(&self, id: i64) -> Result<()> {
        let done = sqlx::query("DELETE FROM webhooks WHERE id = ?").bind(id).execute(&self.pool).await?;
        if done.rows_affected() == 0 { Err(StoreError::NotFound) } else { Ok(()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn crud() {
        let s = Store::in_memory().await.unwrap();
        let env = s
            .create_environment(crate::NewEnvironment {
                id: None,
                name: "e".into(),
                kind: crane_core::model::EnvironmentKind::Docker,
                url: "unix:///x".into(),
                public_url: None,
                group_id: crane_core::model::UNASSIGNED_GROUP_ID,
                tag_ids: vec![],
            })
            .await
            .unwrap();
        let w = Webhook {
            id: 0,
            token: "t".into(),
            resource_id: "svc".into(),
            environment_id: env.id,
            registry_id: 0,
            kind: 1,
        };
        let w = s.create_webhook(&w).await.unwrap();
        assert_eq!(s.webhook_by_token("t").await.unwrap(), w);
        assert!(matches!(s.create_webhook(&w).await, Err(StoreError::Conflict(_))));
        assert_eq!(s.set_webhook_registry(w.id, 3).await.unwrap().registry_id, 3);
        s.delete_webhook(w.id).await.unwrap();
        assert!(s.webhooks().await.unwrap().is_empty());
    }
}
