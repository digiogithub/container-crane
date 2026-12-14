//! Environment groups, tags and environment updates.

use crane_core::model::{Environment, EnvironmentGroupId, EnvironmentId, TagId, UNASSIGNED_GROUP_ID};

use crate::{Result, Store, StoreError, conflict_or};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupRecord {
    pub id: EnvironmentGroupId,
    pub name: String,
    pub description: String,
    pub tag_ids: Vec<TagId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagRecord {
    pub id: TagId,
    pub name: String,
    pub environment_ids: Vec<EnvironmentId>,
    pub group_ids: Vec<EnvironmentGroupId>,
}

/// Changes to an environment; `None` keeps the current value.
#[derive(Debug, Clone, Default)]
pub struct EnvironmentUpdate {
    pub name: Option<String>,
    pub url: Option<String>,
    pub public_url: Option<Option<String>>,
    pub group_id: Option<EnvironmentGroupId>,
    pub tag_ids: Option<Vec<TagId>>,
}

impl Store {
    pub async fn groups(&self) -> Result<Vec<GroupRecord>> {
        let rows: Vec<(i64, String, String)> =
            sqlx::query_as("SELECT id, name, description FROM environment_groups ORDER BY id")
                .fetch_all(&self.pool)
                .await?;
        let tags: Vec<(i64, i64)> =
            sqlx::query_as("SELECT group_id, tag_id FROM environment_group_tags ORDER BY tag_id")
                .fetch_all(&self.pool)
                .await?;
        Ok(rows
            .into_iter()
            .map(|(id, name, description)| GroupRecord {
                id,
                name,
                description,
                tag_ids: tags.iter().filter(|(g, _)| *g == id).map(|(_, t)| *t).collect(),
            })
            .collect())
    }

    pub async fn group(&self, id: EnvironmentGroupId) -> Result<GroupRecord> {
        self.groups().await?.into_iter().find(|g| g.id == id).ok_or(StoreError::NotFound)
    }

    /// Creates a group and moves `environments` into it.
    pub async fn create_group(
        &self,
        name: &str,
        description: &str,
        tag_ids: &[TagId],
        environments: &[EnvironmentId],
    ) -> Result<GroupRecord> {
        let mut tx = self.pool.begin().await?;
        let (id,): (i64,) =
            sqlx::query_as("INSERT INTO environment_groups (name, description) VALUES (?, ?) RETURNING id")
                .bind(name)
                .bind(description)
                .fetch_one(&mut *tx)
                .await?;
        for t in tag_ids {
            sqlx::query("INSERT INTO environment_group_tags (group_id, tag_id) VALUES (?, ?)")
                .bind(id)
                .bind(t)
                .execute(&mut *tx)
                .await
                .map_err(|e| conflict_or(e, "unknown tag"))?;
        }
        for e in environments {
            sqlx::query("UPDATE environments SET group_id = ? WHERE id = ?").bind(id).bind(e).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        self.group(id).await
    }

    pub async fn update_group(
        &self,
        id: EnvironmentGroupId,
        name: Option<&str>,
        description: Option<&str>,
        tag_ids: Option<&[TagId]>,
    ) -> Result<GroupRecord> {
        let mut tx = self.pool.begin().await?;
        let r = sqlx::query(
            "UPDATE environment_groups SET name = COALESCE(?, name), description = COALESCE(?, description) WHERE id = ?",
        )
        .bind(name)
        .bind(description)
        .bind(id)
        .execute(&mut *tx)
        .await?;
        if r.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        if let Some(tags) = tag_ids {
            sqlx::query("DELETE FROM environment_group_tags WHERE group_id = ?").bind(id).execute(&mut *tx).await?;
            for t in tags {
                sqlx::query("INSERT INTO environment_group_tags (group_id, tag_id) VALUES (?, ?)")
                    .bind(id)
                    .bind(t)
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| conflict_or(e, "unknown tag"))?;
            }
        }
        tx.commit().await?;
        self.group(id).await
    }

    /// Deletes a group; its environments go back to "Unassigned" and its role bindings
    /// are removed. The Unassigned group cannot be deleted.
    pub async fn delete_group(&self, id: EnvironmentGroupId) -> Result<()> {
        if id == UNASSIGNED_GROUP_ID {
            return Err(StoreError::Invalid("the Unassigned group cannot be deleted".into()));
        }
        let mut tx = self.pool.begin().await?;
        sqlx::query("UPDATE environments SET group_id = ? WHERE group_id = ?")
            .bind(UNASSIGNED_GROUP_ID)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM role_bindings WHERE scope_kind = 'environment_group' AND scope_id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        let r = sqlx::query("DELETE FROM environment_groups WHERE id = ?").bind(id).execute(&mut *tx).await?;
        if r.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn tags(&self) -> Result<Vec<TagRecord>> {
        let rows: Vec<(i64, String)> =
            sqlx::query_as("SELECT id, name FROM tags ORDER BY name").fetch_all(&self.pool).await?;
        let envs: Vec<(i64, i64)> =
            sqlx::query_as("SELECT tag_id, environment_id FROM environment_tags").fetch_all(&self.pool).await?;
        let groups: Vec<(i64, i64)> =
            sqlx::query_as("SELECT tag_id, group_id FROM environment_group_tags").fetch_all(&self.pool).await?;
        Ok(rows
            .into_iter()
            .map(|(id, name)| TagRecord {
                id,
                name,
                environment_ids: envs.iter().filter(|(t, _)| *t == id).map(|(_, e)| *e).collect(),
                group_ids: groups.iter().filter(|(t, _)| *t == id).map(|(_, g)| *g).collect(),
            })
            .collect())
    }

    pub async fn delete_tag(&self, id: TagId) -> Result<()> {
        let r = sqlx::query("DELETE FROM tags WHERE id = ?").bind(id).execute(&self.pool).await?;
        if r.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub async fn update_environment(&self, id: EnvironmentId, u: EnvironmentUpdate) -> Result<Environment> {
        let mut tx = self.pool.begin().await?;
        let (has_public, public) = match u.public_url {
            Some(p) => (true, p),
            None => (false, None),
        };
        let r = sqlx::query(
            "UPDATE environments SET name = COALESCE(?, name), url = COALESCE(?, url), \
             public_url = CASE WHEN ? THEN ? ELSE public_url END, group_id = COALESCE(?, group_id) WHERE id = ?",
        )
        .bind(&u.name)
        .bind(&u.url)
        .bind(has_public)
        .bind(&public)
        .bind(u.group_id)
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(|e| conflict_or(e, "unknown group"))?;
        if r.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        if let Some(tags) = &u.tag_ids {
            sqlx::query("DELETE FROM environment_tags WHERE environment_id = ?").bind(id).execute(&mut *tx).await?;
            for t in tags {
                sqlx::query("INSERT INTO environment_tags (environment_id, tag_id) VALUES (?, ?)")
                    .bind(id)
                    .bind(t)
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| conflict_or(e, "unknown tag"))?;
            }
        }
        tx.commit().await?;
        self.environment(id).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NewEnvironment;
    use crane_core::model::EnvironmentKind;

    #[tokio::test]
    async fn groups_tags_and_updates() {
        let s = Store::in_memory().await.unwrap();
        let prod = s.create_tag("prod").await.unwrap();
        let e = s
            .create_environment(NewEnvironment {
                id: None,
                name: "a".into(),
                kind: EnvironmentKind::Docker,
                url: "unix:///x".into(),
                public_url: None,
                group_id: UNASSIGNED_GROUP_ID,
                tag_ids: vec![],
            })
            .await
            .unwrap();
        let g = s.create_group("edge", "edge sites", &[prod], &[e.id]).await.unwrap();
        assert_eq!(s.environment(e.id).await.unwrap().group_id, g.id);
        assert_eq!(g.tag_ids, [prod]);
        assert!(s.create_group("x", "", &[999], &[]).await.is_err());

        let up = s
            .update_environment(
                e.id,
                EnvironmentUpdate {
                    name: Some("b".into()),
                    public_url: Some(Some("h".into())),
                    tag_ids: Some(vec![prod]),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!((up.name.as_str(), up.public_url.as_deref(), up.tag_ids.clone()), ("b", Some("h"), vec![prod]));
        assert!(
            s.update_environment(e.id, EnvironmentUpdate { group_id: Some(99), ..Default::default() }).await.is_err()
        );

        let t = &s.tags().await.unwrap()[0];
        assert_eq!((t.environment_ids.clone(), t.group_ids.clone()), (vec![e.id], vec![g.id]));
        s.update_group(g.id, Some("edges"), None, Some(&[])).await.unwrap();
        assert!(s.group(g.id).await.unwrap().tag_ids.is_empty());
        assert!(matches!(s.delete_group(UNASSIGNED_GROUP_ID).await, Err(StoreError::Invalid(_))));
        s.delete_group(g.id).await.unwrap();
        assert_eq!(s.environment(e.id).await.unwrap().group_id, UNASSIGNED_GROUP_ID);
        s.delete_tag(prod).await.unwrap();
        assert!(s.environment(e.id).await.unwrap().tag_ids.is_empty());
    }
}
