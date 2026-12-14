//! Custom templates.

use crate::{GitConfig, Result, Store, StoreError};

#[derive(Debug, Clone, PartialEq)]
pub struct CustomTemplateRecord {
    pub id: i64,
    pub title: String,
    pub description: String,
    pub note: String,
    pub logo: String,
    /// 1 Linux, 2 Windows.
    pub platform: i64,
    /// Stack type: 1 Swarm, 2 compose, 3 Kubernetes.
    pub template_type: i64,
    pub entry_point: String,
    pub created_by_user_id: i64,
    pub variables: serde_json::Value,
    pub is_compose_format: bool,
    pub git: Option<GitConfig>,
}

/// Input for create and update (`id` and `created_by_user_id` are ignored by update).
pub type NewCustomTemplate = CustomTemplateRecord;

type Row = (i64, String, String, String, String, i64, i64, String, i64, String, bool, Option<String>);

fn from_row(r: Row) -> Result<CustomTemplateRecord> {
    let (
        id,
        title,
        description,
        note,
        logo,
        platform,
        template_type,
        entry_point,
        created_by_user_id,
        vars,
        compose,
        git,
    ) = r;
    Ok(CustomTemplateRecord {
        id,
        title,
        description,
        note,
        logo,
        platform,
        template_type,
        entry_point,
        created_by_user_id,
        variables: serde_json::from_str(&vars)?,
        is_compose_format: compose,
        git: git.map(|g| serde_json::from_str(&g)).transpose()?,
    })
}

macro_rules! select {
    ($rest:literal) => {
        concat!(
            "SELECT id, title, description, note, logo, platform, template_type, entry_point, created_by_user_id, \
             variables, is_compose_format, git FROM custom_templates ",
            $rest
        )
    };
}

fn git_json(g: &Option<GitConfig>) -> Result<Option<String>> {
    Ok(g.as_ref().map(serde_json::to_string).transpose()?)
}

impl Store {
    pub async fn custom_templates(&self) -> Result<Vec<CustomTemplateRecord>> {
        let rows: Vec<Row> = sqlx::query_as(select!("ORDER BY id")).fetch_all(&self.pool).await?;
        rows.into_iter().map(from_row).collect()
    }

    pub async fn custom_template(&self, id: i64) -> Result<CustomTemplateRecord> {
        let row: Option<Row> = sqlx::query_as(select!("WHERE id = ?")).bind(id).fetch_optional(&self.pool).await?;
        from_row(row.ok_or(StoreError::NotFound)?)
    }

    pub async fn create_custom_template(&self, t: &NewCustomTemplate) -> Result<CustomTemplateRecord> {
        let (id,): (i64,) = sqlx::query_as(
            "INSERT INTO custom_templates (title, description, note, logo, platform, template_type, entry_point, \
             created_by_user_id, variables, is_compose_format, git) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
        )
        .bind(&t.title)
        .bind(&t.description)
        .bind(&t.note)
        .bind(&t.logo)
        .bind(t.platform)
        .bind(t.template_type)
        .bind(&t.entry_point)
        .bind(t.created_by_user_id)
        .bind(serde_json::to_string(&t.variables)?)
        .bind(t.is_compose_format)
        .bind(git_json(&t.git)?)
        .fetch_one(&self.pool)
        .await?;
        self.custom_template(id).await
    }

    pub async fn update_custom_template(&self, t: &CustomTemplateRecord) -> Result<CustomTemplateRecord> {
        let done = sqlx::query(
            "UPDATE custom_templates SET title = ?, description = ?, note = ?, logo = ?, platform = ?, template_type = ?, \
             entry_point = ?, variables = ?, is_compose_format = ?, git = ? WHERE id = ?",
        )
        .bind(&t.title)
        .bind(&t.description)
        .bind(&t.note)
        .bind(&t.logo)
        .bind(t.platform)
        .bind(t.template_type)
        .bind(&t.entry_point)
        .bind(serde_json::to_string(&t.variables)?)
        .bind(t.is_compose_format)
        .bind(git_json(&t.git)?)
        .bind(t.id)
        .execute(&self.pool)
        .await?;
        if done.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        self.custom_template(t.id).await
    }

    pub async fn delete_custom_template(&self, id: i64) -> Result<()> {
        let done = sqlx::query("DELETE FROM custom_templates WHERE id = ?").bind(id).execute(&self.pool).await?;
        if done.rows_affected() == 0 { Err(StoreError::NotFound) } else { Ok(()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn crud() {
        let s = Store::in_memory().await.unwrap();
        let mut t = s
            .create_custom_template(&CustomTemplateRecord {
                id: 0,
                title: "nginx".into(),
                description: "web".into(),
                note: String::new(),
                logo: String::new(),
                platform: 1,
                template_type: 2,
                entry_point: "docker-compose.yml".into(),
                created_by_user_id: 4,
                variables: serde_json::json!([{"name": "PORT"}]),
                is_compose_format: false,
                git: None,
            })
            .await
            .unwrap();
        assert_eq!(t.variables[0]["name"], "PORT");
        t.title = "nginx2".into();
        assert_eq!(s.update_custom_template(&t).await.unwrap().title, "nginx2");
        assert_eq!(s.custom_templates().await.unwrap().len(), 1);
        s.delete_custom_template(t.id).await.unwrap();
        assert!(matches!(s.custom_template(t.id).await, Err(StoreError::NotFound)));
    }
}
