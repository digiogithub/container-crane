//! Container registries.

use crate::{Result, Store, StoreError, conflict_or};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryRecord {
    pub id: i64,
    pub name: String,
    /// Compatible type code (1 Quay, 2 Azure, 3 custom, 4 GitLab, 5 ProGet, 6 Docker Hub, 7 ECR, 8 GitHub).
    pub kind: i64,
    pub url: String,
    pub base_url: String,
    pub username: String,
    /// Secret id of the encrypted password (`None`: anonymous).
    pub password_secret: Option<i64>,
}

/// Input for create/update; `id` is only honoured by create (imports keep ids).
#[derive(Debug, Clone)]
pub struct NewRegistry {
    pub id: Option<i64>,
    pub name: String,
    pub kind: i64,
    pub url: String,
    pub base_url: String,
    pub username: String,
    pub password_secret: Option<i64>,
}

type Row = (i64, String, i64, String, String, String, Option<i64>);

fn from_row((id, name, kind, url, base_url, username, password_secret): Row) -> RegistryRecord {
    RegistryRecord { id, name, kind, url, base_url, username, password_secret }
}

impl Store {
    pub async fn registries(&self) -> Result<Vec<RegistryRecord>> {
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT id, name, kind, url, base_url, username, password_secret FROM registries ORDER BY id",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(from_row).collect())
    }

    pub async fn registry(&self, id: i64) -> Result<RegistryRecord> {
        let row: Option<Row> = sqlx::query_as(
            "SELECT id, name, kind, url, base_url, username, password_secret FROM registries WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        row.map(from_row).ok_or(StoreError::NotFound)
    }

    pub async fn create_registry(&self, r: NewRegistry) -> Result<RegistryRecord> {
        let (id,): (i64,) = sqlx::query_as(
            "INSERT INTO registries (id, name, kind, url, base_url, username, password_secret) \
             VALUES (?, ?, ?, ?, ?, ?, ?) RETURNING id",
        )
        .bind(r.id)
        .bind(&r.name)
        .bind(r.kind)
        .bind(&r.url)
        .bind(&r.base_url)
        .bind(&r.username)
        .bind(r.password_secret)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| conflict_or(e, "a registry with this name already exists"))?;
        self.registry(id).await
    }

    /// Replaces every field (the caller merges with the current record).
    pub async fn update_registry(&self, id: i64, r: NewRegistry) -> Result<RegistryRecord> {
        let n = sqlx::query(
            "UPDATE registries SET name = ?, kind = ?, url = ?, base_url = ?, username = ?, password_secret = ? \
             WHERE id = ?",
        )
        .bind(&r.name)
        .bind(r.kind)
        .bind(&r.url)
        .bind(&r.base_url)
        .bind(&r.username)
        .bind(r.password_secret)
        .bind(id)
        .execute(&self.pool)
        .await
        .map_err(|e| conflict_or(e, "a registry with this name already exists"))?;
        if n.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        self.registry(id).await
    }

    pub async fn delete_registry(&self, id: i64) -> Result<()> {
        let n = sqlx::query("DELETE FROM registries WHERE id = ?").bind(id).execute(&self.pool).await?;
        if n.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new(name: &str) -> NewRegistry {
        NewRegistry {
            id: None,
            name: name.into(),
            kind: 3,
            url: "registry.example.com".into(),
            base_url: String::new(),
            username: "u".into(),
            password_secret: None,
        }
    }

    #[tokio::test]
    async fn crud() {
        let s = Store::in_memory().await.unwrap();
        let r = s.create_registry(new("one")).await.unwrap();
        assert!(matches!(s.create_registry(new("one")).await, Err(StoreError::Conflict(_))));
        let u = s.update_registry(r.id, NewRegistry { url: "ghcr.io".into(), ..new("one") }).await.unwrap();
        assert_eq!(u.url, "ghcr.io");
        assert_eq!(s.registries().await.unwrap().len(), 1);
        s.delete_registry(r.id).await.unwrap();
        assert!(matches!(s.registry(r.id).await, Err(StoreError::NotFound)));
    }
}
