//! Resource controls (see `crane_core::ownership`).

use crane_core::ownership::ResourceControl;

use crate::{Result, Store, StoreError, conflict_or};

type Row = (i64, i64, String, bool, bool, String, String, String);

fn from_row((id, resource_type, resource_id, public, administrators_only, users, teams, subs): Row) -> ResourceControl {
    ResourceControl {
        id,
        resource_type,
        resource_id,
        public,
        administrators_only,
        users: serde_json::from_str(&users).unwrap_or_default(),
        teams: serde_json::from_str(&teams).unwrap_or_default(),
        sub_resource_ids: serde_json::from_str(&subs).unwrap_or_default(),
    }
}

macro_rules! select {
    ($rest:literal) => {
        concat!(
            "SELECT id, resource_type, resource_id, public, administrators_only, users, teams, sub_resource_ids \
             FROM resource_controls ",
            $rest
        )
    };
}

fn json<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "[]".into())
}

impl Store {
    pub async fn resource_controls(&self) -> Result<Vec<ResourceControl>> {
        let rows: Vec<Row> = sqlx::query_as(select!("ORDER BY id")).fetch_all(&self.pool).await?;
        Ok(rows.into_iter().map(from_row).collect())
    }

    pub async fn resource_control(&self, id: i64) -> Result<ResourceControl> {
        let row: Option<Row> = sqlx::query_as(select!("WHERE id = ?")).bind(id).fetch_optional(&self.pool).await?;
        row.map(from_row).ok_or(StoreError::NotFound)
    }

    pub async fn resource_control_for(&self, resource_type: i64, resource_id: &str) -> Result<Option<ResourceControl>> {
        let row: Option<Row> = sqlx::query_as(select!("WHERE resource_type = ? AND resource_id = ?"))
            .bind(resource_type)
            .bind(resource_id)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.map(from_row))
    }

    /// Creates a control; `Conflict` when the resource already has one.
    pub async fn create_resource_control(&self, rc: &ResourceControl) -> Result<ResourceControl> {
        let (id,): (i64,) = sqlx::query_as(
            "INSERT INTO resource_controls (resource_type, resource_id, public, administrators_only, users, teams, sub_resource_ids) \
             VALUES (?, ?, ?, ?, ?, ?, ?) RETURNING id",
        )
        .bind(rc.resource_type)
        .bind(&rc.resource_id)
        .bind(rc.public)
        .bind(rc.administrators_only)
        .bind(json(&rc.users))
        .bind(json(&rc.teams))
        .bind(json(&rc.sub_resource_ids))
        .fetch_one(&self.pool)
        .await
        .map_err(|e| conflict_or(e, "resource control"))?;
        self.resource_control(id).await
    }

    /// Replaces the access fields of a control.
    pub async fn update_resource_control(&self, rc: &ResourceControl) -> Result<ResourceControl> {
        let done = sqlx::query(
            "UPDATE resource_controls SET public = ?, administrators_only = ?, users = ?, teams = ?, sub_resource_ids = ? WHERE id = ?",
        )
        .bind(rc.public)
        .bind(rc.administrators_only)
        .bind(json(&rc.users))
        .bind(json(&rc.teams))
        .bind(json(&rc.sub_resource_ids))
        .bind(rc.id)
        .execute(&self.pool)
        .await?;
        if done.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        self.resource_control(rc.id).await
    }

    pub async fn delete_resource_control(&self, id: i64) -> Result<()> {
        let done = sqlx::query("DELETE FROM resource_controls WHERE id = ?").bind(id).execute(&self.pool).await?;
        if done.rows_affected() == 0 { Err(StoreError::NotFound) } else { Ok(()) }
    }

    pub async fn delete_resource_control_for(&self, resource_type: i64, resource_id: &str) -> Result<()> {
        sqlx::query("DELETE FROM resource_controls WHERE resource_type = ? AND resource_id = ?")
            .bind(resource_type)
            .bind(resource_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn crud() {
        let s = Store::in_memory().await.unwrap();
        let rc = ResourceControl { resource_type: 1, resource_id: "abc".into(), users: vec![2], ..Default::default() };
        let c = s.create_resource_control(&rc).await.unwrap();
        assert_eq!(c.users, vec![2]);
        assert!(matches!(s.create_resource_control(&rc).await, Err(StoreError::Conflict(_))));
        let mut u = c.clone();
        u.public = true;
        u.teams = vec![3];
        assert_eq!(s.update_resource_control(&u).await.unwrap().teams, vec![3]);
        assert!(s.resource_control_for(1, "abc").await.unwrap().unwrap().public);
        s.delete_resource_control_for(1, "abc").await.unwrap();
        assert!(s.resource_control_for(1, "abc").await.unwrap().is_none());
    }
}
