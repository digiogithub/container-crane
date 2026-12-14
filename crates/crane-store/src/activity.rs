//! Activity log (who changed what, ADR 0007).

use serde::Serialize;

use crate::{Result, Store};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ActivityEntry {
    pub id: i64,
    pub ts: i64,
    pub user_id: Option<i64>,
    pub username: String,
    pub action: String,
    pub target: String,
    pub environment_id: Option<i64>,
    pub result: String,
}

/// Input for [`Store::log_activity`].
#[derive(Debug, Clone)]
pub struct NewActivity {
    pub user_id: Option<i64>,
    pub username: String,
    pub action: String,
    pub target: String,
    pub environment_id: Option<i64>,
    pub result: String,
}

/// Largest page a log query returns (exports page through it).
pub const MAX_PAGE: i64 = 10_000;

/// Filters of the activity and authentication logs.
#[derive(Debug, Clone, Default)]
pub struct LogFilter {
    pub before: Option<i64>,
    pub limit: i64,
    pub user: Option<String>,
    pub environment_id: Option<i64>,
    pub since: Option<i64>,
    pub until: Option<i64>,
    pub search: Option<String>,
    /// Authentication log only: `success` or `failure`.
    pub result: Option<String>,
}

/// One authentication attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AuthLogEntry {
    pub id: i64,
    pub ts: i64,
    pub username: String,
    pub origin: String,
    pub method: String,
    pub result: String,
    pub reason: String,
}

type Row = (i64, i64, Option<i64>, String, String, String, Option<i64>, String);

impl Store {
    pub async fn log_activity(&self, a: NewActivity) -> Result<()> {
        sqlx::query(
            "INSERT INTO activity_log (user_id, username, action, target, environment_id, result) VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(a.user_id)
        .bind(&a.username)
        .bind(&a.action)
        .bind(&a.target)
        .bind(a.environment_id)
        .bind(&a.result)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Newest first. `before` pages backwards by id.
    pub async fn activity(&self, before: Option<i64>, limit: i64) -> Result<Vec<ActivityEntry>> {
        self.activity_filtered(&LogFilter { before, limit, ..Default::default() }).await
    }

    /// Newest first, filtered: `user` (exact username), `environment_id`, `since`/`until`
    /// (unix seconds, inclusive), `search` (substring of user, action, target or result).
    pub async fn activity_filtered(&self, f: &LogFilter) -> Result<Vec<ActivityEntry>> {
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT id, ts, user_id, username, action, target, environment_id, result FROM activity_log \
             WHERE id < ?1 AND (?2 IS NULL OR username = ?2) AND (?3 IS NULL OR environment_id = ?3) \
             AND (?4 IS NULL OR ts >= ?4) AND (?5 IS NULL OR ts <= ?5) \
             AND (?6 IS NULL OR instr(lower(username || ' ' || action || ' ' || target || ' ' || result), lower(?6)) > 0) \
             ORDER BY id DESC LIMIT ?7",
        )
        .bind(f.before.unwrap_or(i64::MAX))
        .bind(f.user.as_deref())
        .bind(f.environment_id)
        .bind(f.since)
        .bind(f.until)
        .bind(f.search.as_deref())
        .bind(f.limit.clamp(1, MAX_PAGE))
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| ActivityEntry {
                id: r.0,
                ts: r.1,
                user_id: r.2,
                username: r.3,
                action: r.4,
                target: r.5,
                environment_id: r.6,
                result: r.7,
            })
            .collect())
    }

    /// Authentication attempts, newest first, with the same filters (`search` matches
    /// origin, method, result and reason; `environment_id` is ignored).
    pub async fn auth_log(&self, f: &LogFilter) -> Result<Vec<AuthLogEntry>> {
        let rows: Vec<(i64, i64, String, String, String, String, String)> = sqlx::query_as(
            "SELECT id, ts, username, origin, method, result, reason FROM auth_log \
             WHERE id < ?1 AND (?2 IS NULL OR username = ?2) \
             AND (?3 IS NULL OR ts >= ?3) AND (?4 IS NULL OR ts <= ?4) \
             AND (?5 IS NULL OR instr(lower(username || ' ' || origin || ' ' || method || ' ' || result || ' ' || reason), lower(?5)) > 0) \
             AND (?7 IS NULL OR result = ?7) \
             ORDER BY id DESC LIMIT ?6",
        )
        .bind(f.before.unwrap_or(i64::MAX))
        .bind(f.user.as_deref())
        .bind(f.since)
        .bind(f.until)
        .bind(f.search.as_deref())
        .bind(f.limit.clamp(1, MAX_PAGE))
        .bind(f.result.as_deref())
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| AuthLogEntry {
                id: r.0,
                ts: r.1,
                username: r.2,
                origin: r.3,
                method: r.4,
                result: r.5,
                reason: r.6,
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn log_and_page() {
        let s = Store::in_memory().await.unwrap();
        for i in 0..5 {
            s.log_activity(NewActivity {
                user_id: Some(1),
                username: "admin".into(),
                action: "POST".into(),
                target: format!("/api/x/{i}"),
                environment_id: None,
                result: "200".into(),
            })
            .await
            .unwrap();
        }
        let first = s.activity(None, 2).await.unwrap();
        assert_eq!(first.iter().map(|e| e.target.as_str()).collect::<Vec<_>>(), ["/api/x/4", "/api/x/3"]);
        let next = s.activity(Some(first[1].id), 10).await.unwrap();
        assert_eq!(next.len(), 3);
    }

    #[tokio::test]
    async fn filters() {
        let s = Store::in_memory().await.unwrap();
        for (user, env, target) in
            [("ana", Some(1), "/api/stacks"), ("bob", Some(2), "/api/users"), ("ana", None, "/api/teams")]
        {
            s.log_activity(NewActivity {
                user_id: None,
                username: user.into(),
                action: "POST".into(),
                target: target.into(),
                environment_id: env,
                result: "201".into(),
            })
            .await
            .unwrap();
        }
        let f = |user: Option<&str>, env: Option<i64>, search: Option<&str>| LogFilter {
            limit: 100,
            user: user.map(Into::into),
            environment_id: env,
            search: search.map(Into::into),
            ..Default::default()
        };
        let targets = |v: Vec<ActivityEntry>| v.into_iter().map(|e| e.target).collect::<Vec<_>>();
        assert_eq!(
            targets(s.activity_filtered(&f(Some("ana"), None, None)).await.unwrap()),
            ["/api/teams", "/api/stacks"]
        );
        assert_eq!(targets(s.activity_filtered(&f(None, Some(2), None)).await.unwrap()), ["/api/users"]);
        assert_eq!(targets(s.activity_filtered(&f(None, None, Some("STACK"))).await.unwrap()), ["/api/stacks"]);
        let future = LogFilter { limit: 100, since: Some(i64::MAX - 1), ..Default::default() };
        assert!(s.activity_filtered(&future).await.unwrap().is_empty());

        s.log_auth("ana", "10.0.0.1", "password", false, "bad password").await.unwrap();
        s.log_auth("ana", "10.0.0.1", "password", true, "").await.unwrap();
        let fails = s.auth_log(&f(Some("ana"), None, Some("failure"))).await.unwrap();
        assert_eq!((fails.len(), fails[0].reason.as_str()), (1, "bad password"));
        let ok =
            LogFilter { limit: 100, result: Some("success".into()), search: Some("10.0".into()), ..Default::default() };
        assert_eq!(s.auth_log(&ok).await.unwrap().len(), 1);
    }
}
