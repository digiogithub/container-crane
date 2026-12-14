//! GitOps sources (ADR 0017).

use crate::{Result, Store, StoreError, conflict_or};

/// A stored Git source. The password lives encrypted in `secrets`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitSource {
    pub id: i64,
    pub name: String,
    pub url: String,
    pub username: String,
    pub password_secret: Option<i64>,
    pub tls_skip_verify: bool,
    /// Check interval as the client wrote it (`5m`); empty: never checked in the background.
    pub interval: String,
    pub owner_id: Option<i64>,
    pub administrators_only: bool,
    pub public: bool,
    pub user_ids: Vec<i64>,
    pub team_ids: Vec<i64>,
    /// `unknown`, `healthy` or `error`.
    pub status: String,
    pub status_error: String,
    /// Unix time of the last successful check (0: never).
    pub last_sync: i64,
    pub created_at: i64,
}

type Row = (
    i64,
    String,
    String,
    String,
    Option<i64>,
    bool,
    String,
    Option<i64>,
    bool,
    bool,
    String,
    String,
    String,
    String,
    i64,
    i64,
);

macro_rules! columns {
    () => {
        "id, name, url, username, password_secret, tls_skip_verify, interval_text, owner_id, \
         administrators_only, public, user_ids, team_ids, status, status_error, last_sync, created_at"
    };
}

fn from_row(r: Row) -> GitSource {
    let ids = |s: &str| serde_json::from_str::<Vec<i64>>(s).unwrap_or_default();
    GitSource {
        id: r.0,
        name: r.1,
        url: r.2,
        username: r.3,
        password_secret: r.4,
        tls_skip_verify: r.5,
        interval: r.6,
        owner_id: r.7,
        administrators_only: r.8,
        public: r.9,
        user_ids: ids(&r.10),
        team_ids: ids(&r.11),
        status: r.12,
        status_error: r.13,
        last_sync: r.14,
        created_at: r.15,
    }
}

impl Store {
    pub async fn git_sources(&self) -> Result<Vec<GitSource>> {
        let rows: Vec<Row> = sqlx::query_as(concat!("SELECT ", columns!(), " FROM gitops_sources ORDER BY id"))
            .fetch_all(&self.pool)
            .await?;
        Ok(rows.into_iter().map(from_row).collect())
    }

    pub async fn git_source(&self, id: i64) -> Result<GitSource> {
        let row: Option<Row> = sqlx::query_as(concat!("SELECT ", columns!(), " FROM gitops_sources WHERE id = ?"))
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        row.map(from_row).ok_or(StoreError::NotFound)
    }

    /// Inserts `s` (its `id`, status fields and `created_at` are ignored).
    pub async fn create_git_source(&self, s: &GitSource) -> Result<GitSource> {
        let (id,): (i64,) = sqlx::query_as(
            "INSERT INTO gitops_sources (name, url, username, password_secret, tls_skip_verify, interval_text, \
             owner_id, administrators_only, public, user_ids, team_ids) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
        )
        .bind(&s.name)
        .bind(&s.url)
        .bind(&s.username)
        .bind(s.password_secret)
        .bind(s.tls_skip_verify)
        .bind(&s.interval)
        .bind(s.owner_id)
        .bind(s.administrators_only)
        .bind(s.public)
        .bind(serde_json::to_string(&s.user_ids)?)
        .bind(serde_json::to_string(&s.team_ids)?)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| conflict_or(e, "a source with this name already exists"))?;
        self.git_source(id).await
    }

    /// Saves the settings and access of `s` (not its status).
    pub async fn update_git_source(&self, s: &GitSource) -> Result<GitSource> {
        let n = sqlx::query(
            "UPDATE gitops_sources SET name = ?, url = ?, username = ?, password_secret = ?, tls_skip_verify = ?, \
             interval_text = ?, administrators_only = ?, public = ?, user_ids = ?, team_ids = ? WHERE id = ?",
        )
        .bind(&s.name)
        .bind(&s.url)
        .bind(&s.username)
        .bind(s.password_secret)
        .bind(s.tls_skip_verify)
        .bind(&s.interval)
        .bind(s.administrators_only)
        .bind(s.public)
        .bind(serde_json::to_string(&s.user_ids)?)
        .bind(serde_json::to_string(&s.team_ids)?)
        .bind(s.id)
        .execute(&self.pool)
        .await
        .map_err(|e| conflict_or(e, "a source with this name already exists"))?;
        if n.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        self.git_source(s.id).await
    }

    /// Records a check: `error` empty means healthy (and moves `last_sync` to `now`).
    pub async fn set_git_source_status(&self, id: i64, error: &str, now: i64) -> Result<()> {
        let q = if error.is_empty() {
            sqlx::query("UPDATE gitops_sources SET status = 'healthy', status_error = '', last_sync = ? WHERE id = ?")
                .bind(now)
                .bind(id)
        } else {
            sqlx::query("UPDATE gitops_sources SET status = 'error', status_error = ? WHERE id = ?")
                .bind(error)
                .bind(id)
        };
        q.execute(&self.pool).await?;
        Ok(())
    }

    pub async fn delete_git_source(&self, id: i64) -> Result<()> {
        let n = sqlx::query("DELETE FROM gitops_sources WHERE id = ?").bind(id).execute(&self.pool).await?;
        if n.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn crud_and_status() {
        let s = Store::in_memory().await.unwrap();
        let new = GitSource {
            name: "app".into(),
            url: "https://git.example.com/app.git".into(),
            user_ids: vec![3],
            interval: "5m".into(),
            ..Default::default()
        };
        let a = s.create_git_source(&new).await.unwrap();
        assert_eq!((a.status.as_str(), a.user_ids.as_slice(), a.last_sync), ("unknown", &[3][..], 0));
        assert!(matches!(s.create_git_source(&new).await, Err(StoreError::Conflict(_))));
        let u = s.update_git_source(&GitSource { public: true, team_ids: vec![1, 2], ..a.clone() }).await.unwrap();
        assert!(u.public && u.team_ids == [1, 2]);
        s.set_git_source_status(a.id, "auth failed", 10).await.unwrap();
        let e = s.git_source(a.id).await.unwrap();
        assert_eq!((e.status.as_str(), e.status_error.as_str(), e.last_sync), ("error", "auth failed", 0));
        s.set_git_source_status(a.id, "", 20).await.unwrap();
        let h = s.git_source(a.id).await.unwrap();
        assert_eq!((h.status.as_str(), h.status_error.as_str(), h.last_sync), ("healthy", "", 20));
        s.delete_git_source(a.id).await.unwrap();
        assert!(matches!(s.git_source(a.id).await, Err(StoreError::NotFound)));
        assert!(s.git_sources().await.unwrap().is_empty());
    }
}
