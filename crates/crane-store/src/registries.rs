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

    /// Secret id of the registry's management configuration, if one is set.
    pub async fn registry_management(&self, id: i64) -> Result<Option<i64>> {
        let row: Option<(Option<i64>,)> = sqlx::query_as("SELECT management_secret FROM registries WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        row.map(|r| r.0).ok_or(StoreError::NotFound)
    }

    /// Points the registry at a new management secret (or none); returns the previous
    /// one so the caller can delete it.
    pub async fn set_registry_management(&self, id: i64, secret: Option<i64>) -> Result<Option<i64>> {
        let previous = self.registry_management(id).await?;
        sqlx::query("UPDATE registries SET management_secret = ? WHERE id = ?")
            .bind(secret)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(previous)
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
    async fn management_secret_is_replaced_and_reported() {
        let store = Store::in_memory().await.unwrap();
        let r = store.create_registry(new("m")).await.unwrap();
        assert_eq!(store.registry_management(r.id).await.unwrap(), None);
        let a = store.put_secret("registry-management", b"a").await.unwrap();
        let b = store.put_secret("registry-management", b"b").await.unwrap();
        assert_eq!(store.set_registry_management(r.id, Some(a)).await.unwrap(), None);
        assert_eq!(store.set_registry_management(r.id, Some(b)).await.unwrap(), Some(a));
        assert_eq!(store.registry_management(r.id).await.unwrap(), Some(b));
        assert!(matches!(store.registry_management(999).await, Err(StoreError::NotFound)));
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

/// Who may use a registry on one environment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RegistryAccess {
    pub registry_id: i64,
    pub environment_id: i64,
    pub users: Vec<i64>,
    pub teams: Vec<i64>,
    /// Kubernetes namespaces the registry is offered in (stored for compatibility).
    pub namespaces: Vec<String>,
}

impl RegistryAccess {
    pub fn allows(&self, user: i64, teams: &[i64]) -> bool {
        self.users.contains(&user) || self.teams.iter().any(|t| teams.contains(t))
    }
}

impl Store {
    /// Access rows of every registry on every environment.
    pub async fn registry_accesses(&self) -> Result<Vec<RegistryAccess>> {
        let rows: Vec<(i64, i64, String, String, String)> = sqlx::query_as(
            "SELECT registry_id, environment_id, users, teams, namespaces FROM registry_access ORDER BY registry_id, environment_id",
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|(registry_id, environment_id, u, t, n)| {
                Ok(RegistryAccess {
                    registry_id,
                    environment_id,
                    users: serde_json::from_str(&u).map_err(|e| StoreError::Invalid(e.to_string()))?,
                    teams: serde_json::from_str(&t).map_err(|e| StoreError::Invalid(e.to_string()))?,
                    namespaces: serde_json::from_str(&n).map_err(|e| StoreError::Invalid(e.to_string()))?,
                })
            })
            .collect()
    }

    /// Removes the restriction of a registry on an environment.
    pub async fn clear_registry_access(&self, registry_id: i64, environment_id: i64) -> Result<()> {
        sqlx::query("DELETE FROM registry_access WHERE registry_id = ? AND environment_id = ?")
            .bind(registry_id)
            .bind(environment_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Replaces the access of a registry on an environment (empty lists: administrators
    /// only).
    pub async fn set_registry_access(&self, a: &RegistryAccess) -> Result<()> {
        sqlx::query(
            "INSERT INTO registry_access (registry_id, environment_id, users, teams, namespaces) VALUES (?, ?, ?, ?, ?) \
             ON CONFLICT(registry_id, environment_id) DO UPDATE SET users = excluded.users, teams = excluded.teams, \
             namespaces = excluded.namespaces",
        )
        .bind(a.registry_id)
        .bind(a.environment_id)
        .bind(to_json(&a.users))
        .bind(to_json(&a.teams))
        .bind(to_json(&a.namespaces))
        .execute(&self.pool)
        .await
        .map_err(|e| conflict_or(e, "registry access"))?;
        Ok(())
    }
}

fn to_json<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "[]".into())
}
