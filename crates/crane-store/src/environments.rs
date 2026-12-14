//! Environments, groups and tags.

use crane_core::model::{Environment, EnvironmentGroupId, EnvironmentId, EnvironmentKind, TagId};

use crate::{Result, Store, StoreError};

/// Input for [`Store::create_environment`].
#[derive(Debug, Clone)]
pub struct NewEnvironment {
    pub id: Option<EnvironmentId>,
    pub name: String,
    pub kind: EnvironmentKind,
    pub url: String,
    pub public_url: Option<String>,
    pub group_id: EnvironmentGroupId,
    pub tag_ids: Vec<TagId>,
}

fn kind_to_str(k: EnvironmentKind) -> Result<String> {
    Ok(serde_json::to_value(k)?.as_str().unwrap_or_default().to_owned())
}

fn kind_from_str(s: &str) -> Result<EnvironmentKind> {
    serde_json::from_value(serde_json::Value::String(s.to_owned()))
        .map_err(|_| StoreError::Invalid(format!("environment kind {s}")))
}

type Row = (i64, String, String, String, Option<String>, i64);

impl Store {
    pub async fn create_environment(&self, e: NewEnvironment) -> Result<Environment> {
        let mut tx = self.pool.begin().await?;
        let (id,): (i64,) = sqlx::query_as(
            "INSERT INTO environments (id, name, kind, url, public_url, group_id) VALUES (?, ?, ?, ?, ?, ?) RETURNING id",
        )
        .bind(e.id)
        .bind(&e.name)
        .bind(kind_to_str(e.kind)?)
        .bind(&e.url)
        .bind(&e.public_url)
        .bind(e.group_id)
        .fetch_one(&mut *tx)
        .await?;
        for t in &e.tag_ids {
            sqlx::query("INSERT INTO environment_tags (environment_id, tag_id) VALUES (?, ?)")
                .bind(id)
                .bind(t)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(Environment {
            id,
            name: e.name,
            kind: e.kind,
            url: e.url,
            public_url: e.public_url,
            group_id: e.group_id,
            tag_ids: e.tag_ids,
        })
    }

    pub async fn environments(&self) -> Result<Vec<Environment>> {
        let rows: Vec<Row> =
            sqlx::query_as("SELECT id, name, kind, url, public_url, group_id FROM environments ORDER BY id")
                .fetch_all(&self.pool)
                .await?;
        let tags: Vec<(i64, i64)> =
            sqlx::query_as("SELECT environment_id, tag_id FROM environment_tags ORDER BY tag_id")
                .fetch_all(&self.pool)
                .await?;
        rows.into_iter()
            .map(|(id, name, kind, url, public_url, group_id)| {
                Ok(Environment {
                    id,
                    name,
                    kind: kind_from_str(&kind)?,
                    url,
                    public_url,
                    group_id,
                    tag_ids: tags.iter().filter(|(e, _)| *e == id).map(|(_, t)| *t).collect(),
                })
            })
            .collect()
    }

    pub async fn environment(&self, id: EnvironmentId) -> Result<Environment> {
        // Small tables: reuse the list query to keep one mapping path.
        self.environments().await?.into_iter().find(|e| e.id == id).ok_or(StoreError::NotFound)
    }

    /// Changes an environment's kind (an edge agent tells its platform on first poll).
    pub async fn set_environment_kind(&self, id: EnvironmentId, kind: EnvironmentKind) -> Result<()> {
        let r = sqlx::query("UPDATE environments SET kind = ? WHERE id = ?")
            .bind(kind_to_str(kind)?)
            .bind(id)
            .execute(&self.pool)
            .await?;
        if r.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub async fn delete_environment(&self, id: EnvironmentId) -> Result<()> {
        let r = sqlx::query("DELETE FROM environments WHERE id = ?").bind(id).execute(&self.pool).await?;
        if r.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub async fn create_tag(&self, name: &str) -> Result<TagId> {
        let (id,): (i64,) = sqlx::query_as("INSERT INTO tags (name) VALUES (?) RETURNING id")
            .bind(name)
            .fetch_one(&self.pool)
            .await
            .map_err(|e| crate::conflict_or(e, "tag already exists"))?;
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crane_core::model::UNASSIGNED_GROUP_ID;

    #[tokio::test]
    async fn create_list_delete() {
        let s = Store::in_memory().await.unwrap();
        let t = s.create_tag("prod").await.unwrap();
        let e = s
            .create_environment(NewEnvironment {
                id: None,
                name: "local".into(),
                kind: EnvironmentKind::Docker,
                url: "unix:///var/run/docker.sock".into(),
                public_url: None,
                group_id: UNASSIGNED_GROUP_ID,
                tag_ids: vec![t],
            })
            .await
            .unwrap();
        let all = s.environments().await.unwrap();
        assert_eq!(all, vec![e.clone()]);
        assert_eq!(s.environment(e.id).await.unwrap().tag_ids, vec![t]);
        s.delete_environment(e.id).await.unwrap();
        assert!(s.environments().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn unknown_group_is_rejected() {
        let s = Store::in_memory().await.unwrap();
        let r = s
            .create_environment(NewEnvironment {
                id: None,
                name: "x".into(),
                kind: EnvironmentKind::KubernetesLocal,
                url: "https://kubernetes.default.svc".into(),
                public_url: None,
                group_id: 99,
                tag_ids: vec![],
            })
            .await;
        assert!(r.is_err());
    }
}
