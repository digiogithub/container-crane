//! Projects (ADR 0018).

use serde::{Deserialize, Serialize};

use crate::{Result, Store, StoreError, conflict_or};

/// A link shown on a project page (application URL, repository, pipeline...).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectLink {
    pub label: String,
    pub url: String,
}

/// A named view over namespaces of one Kubernetes environment.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    #[serde(default)]
    pub id: i64,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub environment_id: i64,
    pub namespaces: Vec<String>,
    #[serde(default)]
    pub links: Vec<ProjectLink>,
    #[serde(default)]
    pub created_at: i64,
}

type Row = (i64, String, String, i64, String, String, i64);

macro_rules! columns {
    () => {
        "id, name, description, environment_id, namespaces, links, created_at"
    };
}

fn from_row(r: Row) -> Project {
    Project {
        id: r.0,
        name: r.1,
        description: r.2,
        environment_id: r.3,
        namespaces: serde_json::from_str(&r.4).unwrap_or_default(),
        links: serde_json::from_str(&r.5).unwrap_or_default(),
        created_at: r.6,
    }
}

const DUPLICATE: &str = "a project with this name already exists";

impl Store {
    pub async fn projects(&self) -> Result<Vec<Project>> {
        let rows: Vec<Row> =
            sqlx::query_as(concat!("SELECT ", columns!(), " FROM projects ORDER BY name COLLATE NOCASE"))
                .fetch_all(&self.pool)
                .await?;
        Ok(rows.into_iter().map(from_row).collect())
    }

    pub async fn project(&self, id: i64) -> Result<Project> {
        let row: Option<Row> = sqlx::query_as(concat!("SELECT ", columns!(), " FROM projects WHERE id = ?"))
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        row.map(from_row).ok_or(StoreError::NotFound)
    }

    /// Inserts `p` (its `id` and `created_at` are ignored).
    pub async fn create_project(&self, p: &Project) -> Result<Project> {
        let (id,): (i64,) = sqlx::query_as(
            "INSERT INTO projects (name, description, environment_id, namespaces, links) \
             VALUES (?, ?, ?, ?, ?) RETURNING id",
        )
        .bind(&p.name)
        .bind(&p.description)
        .bind(p.environment_id)
        .bind(serde_json::to_string(&p.namespaces)?)
        .bind(serde_json::to_string(&p.links)?)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| conflict_or(e, DUPLICATE))?;
        self.project(id).await
    }

    pub async fn update_project(&self, p: &Project) -> Result<Project> {
        let n = sqlx::query(
            "UPDATE projects SET name = ?, description = ?, environment_id = ?, namespaces = ?, links = ? WHERE id = ?",
        )
        .bind(&p.name)
        .bind(&p.description)
        .bind(p.environment_id)
        .bind(serde_json::to_string(&p.namespaces)?)
        .bind(serde_json::to_string(&p.links)?)
        .bind(p.id)
        .execute(&self.pool)
        .await
        .map_err(|e| conflict_or(e, DUPLICATE))?;
        if n.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        self.project(p.id).await
    }

    pub async fn delete_project(&self, id: i64) -> Result<()> {
        let n = sqlx::query("DELETE FROM projects WHERE id = ?").bind(id).execute(&self.pool).await?;
        if n.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crane_core::model::EnvironmentKind;

    #[tokio::test]
    async fn crud() {
        let s = Store::in_memory().await.unwrap();
        let env = s
            .create_environment(crate::NewEnvironment {
                id: None,
                name: "k".into(),
                kind: EnvironmentKind::KubernetesLocal,
                url: String::new(),
                public_url: None,
                group_id: 1,
                tag_ids: vec![],
            })
            .await
            .unwrap();
        let new = Project {
            name: "Meritus".into(),
            environment_id: env.id,
            namespaces: vec!["meritus".into()],
            links: vec![ProjectLink { label: "App".into(), url: "https://app.example.com".into() }],
            ..Default::default()
        };
        let p = s.create_project(&new).await.unwrap();
        assert_eq!((p.namespaces.as_slice(), p.links.len()), (&["meritus".to_owned()][..], 1));
        assert!(matches!(s.create_project(&new).await, Err(StoreError::Conflict(_))));
        let u = s.update_project(&Project { description: "d".into(), ..p.clone() }).await.unwrap();
        assert_eq!(u.description, "d");
        s.delete_environment(env.id).await.unwrap();
        assert!(s.projects().await.unwrap().is_empty(), "removed with its environment");
        assert!(matches!(s.delete_project(p.id).await, Err(StoreError::NotFound)));
    }
}
