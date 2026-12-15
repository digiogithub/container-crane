//! Persistent notifications, per-user read state and outbound channels (ADR 0016).

use serde::{Deserialize, Serialize};

use crate::{Result, Store, StoreError, conflict_or};

/// Severity of a notification; ordered (`Info < Warning < Error`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NotificationLevel {
    Info,
    Warning,
    Error,
}

impl NotificationLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Warning => "warning",
            Self::Error => "error",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "info" => Some(Self::Info),
            "warning" => Some(Self::Warning),
            "error" => Some(Self::Error),
            _ => None,
        }
    }
}

/// A stored notification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    pub id: i64,
    pub ts: i64,
    pub level: NotificationLevel,
    pub kind: String,
    pub title: String,
    pub message: String,
    pub environment_id: Option<i64>,
    pub link: Option<String>,
    /// The project the event is about (routes it to the project's channels).
    pub project_id: Option<i64>,
    /// The Kubernetes namespace it concerns (hidden from users without access to it).
    pub namespace: Option<String>,
}

/// Input for [`Store::add_notification`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewNotification {
    pub level: NotificationLevel,
    /// Dotted event name, e.g. `environment.down`.
    pub kind: String,
    pub title: String,
    pub message: String,
    pub environment_id: Option<i64>,
    /// In-app path, e.g. `/stacks/3`.
    pub link: Option<String>,
    pub project_id: Option<i64>,
    pub namespace: Option<String>,
}

/// Notifications older than this are pruned.
pub const NOTIFICATION_RETENTION_SECS: i64 = 90 * 24 * 3600;
/// At most this many notifications are kept (the newest).
pub const NOTIFICATION_KEEP_MAX: i64 = 10_000;

/// Who is asking, for [`Store::notifications`] and [`Store::unread_notifications`].
#[derive(Debug, Clone)]
pub enum NotificationScope {
    /// Administrators: every notification.
    All,
    /// Other users: notifications of these environments only (none without one).
    Environments(Vec<i64>),
    /// Other users, with namespace-restricted access to some environments: every
    /// notification of `full`; of `restricted`, those without a namespace or about one of
    /// the listed namespaces.
    Namespaced { full: Vec<i64>, restricted: Vec<(i64, Vec<String>)> },
}

impl NotificationScope {
    /// `(all, full environments, restricted environments, "env/namespace" pairs)` as
    /// JSON arrays for the queries.
    fn binds(&self) -> Result<(bool, String, String, String)> {
        Ok(match self {
            Self::All => (true, "[]".into(), "[]".into(), "[]".into()),
            Self::Environments(ids) => (false, serde_json::to_string(ids)?, "[]".into(), "[]".into()),
            Self::Namespaced { full, restricted } => {
                let envs: Vec<i64> = restricted.iter().map(|r| r.0).collect();
                let pairs: Vec<String> =
                    restricted.iter().flat_map(|(e, nss)| nss.iter().map(move |n| format!("{e}/{n}"))).collect();
                (false, serde_json::to_string(full)?, serde_json::to_string(&envs)?, serde_json::to_string(&pairs)?)
            }
        })
    }
}

/// Visibility condition shared by the queries (`?1`..`?4` are [`NotificationScope::binds`]).
macro_rules! visible {
    () => {
        "(?1 OR environment_id IN (SELECT value FROM json_each(?2)) \
         OR (environment_id IN (SELECT value FROM json_each(?3)) \
             AND (namespace IS NULL OR (environment_id || '/' || namespace) IN (SELECT value FROM json_each(?4)))))"
    };
}

macro_rules! columns {
    () => {
        "id, ts, level, kind, title, message, environment_id, link, project_id, namespace"
    };
}

macro_rules! channel_columns {
    () => {
        "id, name, url_secret, url_hint, format, min_level, kinds, enabled, last_delivery_at, \
         last_delivery_ok, last_error, project_id, created_by"
    };
}

/// Filters of [`Store::notifications`].
#[derive(Debug, Clone, Default)]
pub struct NotificationFilter {
    /// Only ids below this (paging backwards).
    pub before: Option<i64>,
    pub limit: i64,
    /// Only the notifications this user has not read.
    pub unread_for: Option<i64>,
    /// Only this level and above.
    pub min_level: Option<NotificationLevel>,
}

fn rank(l: Option<NotificationLevel>) -> i64 {
    match l {
        None | Some(NotificationLevel::Info) => 0,
        Some(NotificationLevel::Warning) => 1,
        Some(NotificationLevel::Error) => 2,
    }
}

type Row = (i64, i64, String, String, String, String, Option<i64>, Option<String>, Option<i64>, Option<String>);

fn from_row(r: Row) -> Result<Notification> {
    let level = NotificationLevel::parse(&r.2).ok_or_else(|| StoreError::Invalid(format!("level {}", r.2)))?;
    Ok(Notification {
        id: r.0,
        ts: r.1,
        level,
        kind: r.3,
        title: r.4,
        message: r.5,
        environment_id: r.6,
        link: r.7,
        project_id: r.8,
        namespace: r.9,
    })
}

/// An outbound webhook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationChannel {
    pub id: i64,
    pub name: String,
    /// Secret id of the encrypted URL.
    pub url_secret: i64,
    /// What may be shown of the URL (scheme and host).
    pub url_hint: String,
    /// `generic`, `slack`, `discord` or `google_chat`.
    pub format: String,
    pub min_level: NotificationLevel,
    /// Empty: every kind.
    pub kinds: Vec<String>,
    pub enabled: bool,
    pub last_delivery_at: Option<i64>,
    pub last_delivery_ok: Option<bool>,
    pub last_error: String,
    /// `None`: a global channel (every event); otherwise only this project's events.
    pub project_id: Option<i64>,
    /// User who created it (project channels).
    pub created_by: Option<i64>,
}

/// Input for channel create/update (the caller merges with the current record).
#[derive(Debug, Clone)]
pub struct NewNotificationChannel {
    pub name: String,
    pub url_secret: i64,
    pub url_hint: String,
    pub format: String,
    pub min_level: NotificationLevel,
    pub kinds: Vec<String>,
    pub enabled: bool,
    /// Set on create only (a channel does not move between projects).
    pub project_id: Option<i64>,
    pub created_by: Option<i64>,
}

impl NotificationChannel {
    /// Whether the channel takes a notification of this level and kind.
    pub fn accepts(&self, level: NotificationLevel, kind: &str) -> bool {
        self.enabled && level >= self.min_level && (self.kinds.is_empty() || self.kinds.iter().any(|k| k == kind))
    }

    /// Whether the channel takes `n`: global channels take every event, project channels
    /// only their project's.
    pub fn takes(&self, n: &Notification) -> bool {
        self.accepts(n.level, &n.kind) && self.project_id.is_none_or(|p| n.project_id == Some(p))
    }
}

type ChannelRow = (
    i64,
    String,
    i64,
    String,
    String,
    String,
    String,
    bool,
    Option<i64>,
    Option<bool>,
    String,
    Option<i64>,
    Option<i64>,
);

fn channel_from_row(r: ChannelRow) -> Result<NotificationChannel> {
    Ok(NotificationChannel {
        id: r.0,
        name: r.1,
        url_secret: r.2,
        url_hint: r.3,
        format: r.4,
        min_level: NotificationLevel::parse(&r.5).ok_or_else(|| StoreError::Invalid(format!("level {}", r.5)))?,
        kinds: serde_json::from_str(&r.6)?,
        enabled: r.7,
        last_delivery_at: r.8,
        last_delivery_ok: r.9,
        last_error: r.10,
        project_id: r.11,
        created_by: r.12,
    })
}

impl Store {
    /// Stores a notification and prunes the old ones; returns the stored record.
    pub async fn add_notification(&self, n: &NewNotification) -> Result<Notification> {
        let row: Row = sqlx::query_as(
            "INSERT INTO notifications (level, kind, title, message, environment_id, link, project_id, namespace) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?) \
             RETURNING id, ts, level, kind, title, message, environment_id, link, project_id, namespace",
        )
        .bind(n.level.as_str())
        .bind(&n.kind)
        .bind(&n.title)
        .bind(&n.message)
        .bind(n.environment_id)
        .bind(&n.link)
        .bind(n.project_id)
        .bind(&n.namespace)
        .fetch_one(&self.pool)
        .await?;
        let stored = from_row(row)?;
        self.prune_notifications(stored.ts - NOTIFICATION_RETENTION_SECS, NOTIFICATION_KEEP_MAX).await?;
        Ok(stored)
    }

    /// Deletes notifications older than `older_than` (unix seconds) and all but the newest `keep`.
    pub async fn prune_notifications(&self, older_than: i64, keep: i64) -> Result<u64> {
        let a = sqlx::query("DELETE FROM notifications WHERE ts < ?").bind(older_than).execute(&self.pool).await?;
        let b = sqlx::query(
            "DELETE FROM notifications WHERE id <= (SELECT id FROM notifications ORDER BY id DESC LIMIT 1 OFFSET ?)",
        )
        .bind(keep.max(0))
        .execute(&self.pool)
        .await?;
        Ok(a.rows_affected() + b.rows_affected())
    }

    /// Newest first.
    pub async fn notifications(&self, scope: &NotificationScope, f: &NotificationFilter) -> Result<Vec<Notification>> {
        let (all, full, restricted, pairs) = scope.binds()?;
        let rows: Vec<Row> = sqlx::query_as(concat!(
            "SELECT ",
            columns!(),
            " FROM notifications WHERE ",
            visible!(),
            " AND id < ?5 \
             AND (CASE level WHEN 'info' THEN 0 WHEN 'warning' THEN 1 ELSE 2 END) >= ?6 \
             AND (?7 IS NULL OR id > COALESCE((SELECT last_read_id FROM notification_reads WHERE user_id = ?7), 0)) \
             ORDER BY id DESC LIMIT ?8"
        ))
        .bind(all)
        .bind(full)
        .bind(restricted)
        .bind(pairs)
        .bind(f.before.unwrap_or(i64::MAX))
        .bind(rank(f.min_level))
        .bind(f.unread_for)
        .bind(f.limit.clamp(1, 1000))
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(from_row).collect()
    }

    /// Notifications visible in `scope` that `user_id` has not read.
    pub async fn unread_notifications(&self, scope: &NotificationScope, user_id: i64) -> Result<i64> {
        let (all, full, restricted, pairs) = scope.binds()?;
        let (n,): (i64,) = sqlx::query_as(concat!(
            "SELECT COUNT(*) FROM notifications WHERE ",
            visible!(),
            " AND id > COALESCE((SELECT last_read_id FROM notification_reads WHERE user_id = ?5), 0)"
        ))
        .bind(all)
        .bind(full)
        .bind(restricted)
        .bind(pairs)
        .bind(user_id)
        .fetch_one(&self.pool)
        .await?;
        Ok(n)
    }

    /// The user's read mark: notifications with an id up to it are read.
    pub async fn notification_read_mark(&self, user_id: i64) -> Result<i64> {
        let row: Option<(i64,)> = sqlx::query_as("SELECT last_read_id FROM notification_reads WHERE user_id = ?")
            .bind(user_id)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.map_or(0, |r| r.0))
    }

    /// Marks every notification up to `up_to` (or every one so far, when `None`) read
    /// for the user. The mark never moves backwards.
    pub async fn mark_notifications_read(&self, user_id: i64, up_to: Option<i64>) -> Result<i64> {
        let up_to = match up_to {
            Some(id) => id,
            None => {
                let (max,): (Option<i64>,) =
                    sqlx::query_as("SELECT MAX(id) FROM notifications").fetch_one(&self.pool).await?;
                max.unwrap_or(0)
            }
        };
        let (mark,): (i64,) = sqlx::query_as(
            "INSERT INTO notification_reads (user_id, last_read_id) VALUES (?1, ?2) \
             ON CONFLICT (user_id) DO UPDATE SET last_read_id = MAX(last_read_id, excluded.last_read_id) \
             RETURNING last_read_id",
        )
        .bind(user_id)
        .bind(up_to)
        .fetch_one(&self.pool)
        .await?;
        Ok(mark)
    }

    pub async fn notification_channels(&self) -> Result<Vec<NotificationChannel>> {
        let rows: Vec<ChannelRow> =
            sqlx::query_as(concat!("SELECT ", channel_columns!(), " FROM notification_channels ORDER BY name"))
                .fetch_all(&self.pool)
                .await?;
        rows.into_iter().map(channel_from_row).collect()
    }

    /// The channels of one project.
    pub async fn project_channels(&self, project_id: i64) -> Result<Vec<NotificationChannel>> {
        let rows: Vec<ChannelRow> = sqlx::query_as(concat!(
            "SELECT ",
            channel_columns!(),
            " FROM notification_channels WHERE project_id = ? ORDER BY name"
        ))
        .bind(project_id)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(channel_from_row).collect()
    }

    pub async fn notification_channel(&self, id: i64) -> Result<NotificationChannel> {
        let row: Option<ChannelRow> =
            sqlx::query_as(concat!("SELECT ", channel_columns!(), " FROM notification_channels WHERE id = ?"))
                .bind(id)
                .fetch_optional(&self.pool)
                .await?;
        channel_from_row(row.ok_or(StoreError::NotFound)?)
    }

    pub async fn create_notification_channel(&self, c: &NewNotificationChannel) -> Result<NotificationChannel> {
        let (id,): (i64,) = sqlx::query_as(
            "INSERT INTO notification_channels (name, url_secret, url_hint, format, min_level, kinds, enabled, \
             project_id, created_by) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
        )
        .bind(&c.name)
        .bind(c.url_secret)
        .bind(&c.url_hint)
        .bind(&c.format)
        .bind(c.min_level.as_str())
        .bind(serde_json::to_string(&c.kinds)?)
        .bind(c.enabled)
        .bind(c.project_id)
        .bind(c.created_by)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| conflict_or(e, "a channel with this name already exists"))?;
        self.notification_channel(id).await
    }

    /// Replaces the editable fields (delivery status is kept).
    pub async fn update_notification_channel(
        &self,
        id: i64,
        c: &NewNotificationChannel,
    ) -> Result<NotificationChannel> {
        let n = sqlx::query(
            "UPDATE notification_channels SET name = ?, url_secret = ?, url_hint = ?, format = ?, min_level = ?, \
             kinds = ?, enabled = ? WHERE id = ?",
        )
        .bind(&c.name)
        .bind(c.url_secret)
        .bind(&c.url_hint)
        .bind(&c.format)
        .bind(c.min_level.as_str())
        .bind(serde_json::to_string(&c.kinds)?)
        .bind(c.enabled)
        .bind(id)
        .execute(&self.pool)
        .await
        .map_err(|e| conflict_or(e, "a channel with this name already exists"))?;
        if n.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        self.notification_channel(id).await
    }

    pub async fn delete_notification_channel(&self, id: i64) -> Result<()> {
        let n = sqlx::query("DELETE FROM notification_channels WHERE id = ?").bind(id).execute(&self.pool).await?;
        if n.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    /// Records the outcome of a delivery attempt (`error` empty: success).
    pub async fn set_channel_delivery(&self, id: i64, at: i64, error: &str) -> Result<()> {
        sqlx::query(
            "UPDATE notification_channels SET last_delivery_at = ?, last_delivery_ok = ?, last_error = ? WHERE id = ?",
        )
        .bind(at)
        .bind(error.is_empty())
        .bind(error)
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NewEnvironment, NewUser};
    use crane_core::model::{EnvironmentKind, GlobalRole};

    fn note(level: NotificationLevel, env: Option<i64>, title: &str) -> NewNotification {
        NewNotification {
            level,
            kind: "test".into(),
            title: title.into(),
            message: String::new(),
            environment_id: env,
            link: None,
            project_id: None,
            namespace: None,
        }
    }

    async fn env(s: &Store, name: &str) -> i64 {
        s.create_environment(NewEnvironment {
            id: None,
            name: name.into(),
            kind: EnvironmentKind::Docker,
            url: "unix:///var/run/docker.sock".into(),
            public_url: None,
            group_id: 1,
            tag_ids: vec![],
        })
        .await
        .unwrap()
        .id
    }

    async fn user(s: &Store, name: &str) -> i64 {
        s.create_user(NewUser { id: None, username: name.into(), password_hash: None, role: GlobalRole::User })
            .await
            .unwrap()
            .id
    }

    #[tokio::test]
    async fn namespace_restricted_scope() {
        let s = Store::in_memory().await.unwrap();
        let (e1, e2) = (env(&s, "one").await, env(&s, "two").await);
        let in_ns = |e: i64, ns: Option<&str>, t: &str| NewNotification {
            namespace: ns.map(Into::into),
            ..note(NotificationLevel::Warning, Some(e), t)
        };
        for n in [
            in_ns(e1, None, "one down"),
            in_ns(e1, Some("shop"), "shop web degraded"),
            in_ns(e1, Some("ops"), "ops job failed"),
            in_ns(e2, Some("ops"), "two ops"),
        ] {
            s.add_notification(&n).await.unwrap();
        }
        let page = NotificationFilter { limit: 50, ..Default::default() };
        let scope = NotificationScope::Namespaced { full: vec![], restricted: vec![(e1, vec!["shop".into()])] };
        let titles: Vec<_> = s.notifications(&scope, &page).await.unwrap().into_iter().map(|n| n.title).collect();
        assert_eq!(titles, ["shop web degraded", "one down"]);
        let scope = NotificationScope::Namespaced { full: vec![e2], restricted: vec![(e1, vec!["shop".into()])] };
        assert_eq!(s.unread_notifications(&scope, 1).await.unwrap(), 3);
    }

    #[tokio::test]
    async fn scope_level_and_read_state() {
        let s = Store::in_memory().await.unwrap();
        let (e1, e2) = (env(&s, "one").await, env(&s, "two").await);
        let u = user(&s, "ana").await;
        let a = s.add_notification(&note(NotificationLevel::Error, Some(e1), "e1 down")).await.unwrap();
        s.add_notification(&note(NotificationLevel::Info, Some(e2), "e2 up")).await.unwrap();
        let c = s.add_notification(&note(NotificationLevel::Warning, None, "backup")).await.unwrap();

        let titles = |v: Vec<Notification>| v.into_iter().map(|n| n.title).collect::<Vec<_>>();
        let page = NotificationFilter { limit: 50, ..Default::default() };
        assert_eq!(
            titles(s.notifications(&NotificationScope::All, &page).await.unwrap()),
            ["backup", "e2 up", "e1 down"]
        );
        let mine = NotificationScope::Environments(vec![e1]);
        assert_eq!(titles(s.notifications(&mine, &page).await.unwrap()), ["e1 down"]);
        assert_eq!(
            titles(
                s.notifications(
                    &NotificationScope::All,
                    &NotificationFilter { min_level: Some(NotificationLevel::Warning), ..page.clone() }
                )
                .await
                .unwrap()
            ),
            ["backup", "e1 down"]
        );
        let older = NotificationFilter { before: Some(c.id), limit: 1, ..Default::default() };
        assert_eq!(titles(s.notifications(&NotificationScope::All, &older).await.unwrap()), ["e2 up"]);

        assert_eq!(s.unread_notifications(&NotificationScope::All, u).await.unwrap(), 3);
        assert_eq!(s.unread_notifications(&mine, u).await.unwrap(), 1);
        assert_eq!(s.mark_notifications_read(u, Some(a.id)).await.unwrap(), a.id);
        assert_eq!(s.unread_notifications(&mine, u).await.unwrap(), 0);
        assert_eq!(s.unread_notifications(&NotificationScope::All, u).await.unwrap(), 2);
        let unread = NotificationFilter { unread_for: Some(u), ..page.clone() };
        assert_eq!(titles(s.notifications(&NotificationScope::All, &unread).await.unwrap()), ["backup", "e2 up"]);
        // Never backwards.
        assert_eq!(s.mark_notifications_read(u, Some(0)).await.unwrap(), a.id);
        assert_eq!(s.mark_notifications_read(u, None).await.unwrap(), c.id);
        assert_eq!(s.unread_notifications(&NotificationScope::All, u).await.unwrap(), 0);

        // A deleted environment's notifications become administrator-only.
        s.delete_environment(e1).await.unwrap();
        let all = s.notifications(&NotificationScope::All, &page).await.unwrap();
        assert_eq!(all.iter().find(|n| n.id == a.id).unwrap().environment_id, None);
    }

    #[tokio::test]
    async fn retention() {
        let s = Store::in_memory().await.unwrap();
        for i in 0..5 {
            s.add_notification(&note(NotificationLevel::Info, None, &format!("n{i}"))).await.unwrap();
        }
        assert_eq!(s.prune_notifications(0, 2).await.unwrap(), 3);
        let left = s
            .notifications(&NotificationScope::All, &NotificationFilter { limit: 10, ..Default::default() })
            .await
            .unwrap();
        assert_eq!(left.iter().map(|n| n.title.as_str()).collect::<Vec<_>>(), ["n4", "n3"]);
        assert_eq!(s.prune_notifications(i64::MAX, 100).await.unwrap(), 2);
        // Ids are never reused, so read marks stay meaningful.
        let next = s.add_notification(&note(NotificationLevel::Info, None, "n5")).await.unwrap();
        assert!(next.id > left[0].id);
    }

    #[tokio::test]
    async fn channels() {
        let s = Store::in_memory().await.unwrap();
        let new = NewNotificationChannel {
            name: "ops".into(),
            url_secret: 1,
            url_hint: "https://hooks.example.com/…".into(),
            format: "slack".into(),
            min_level: NotificationLevel::Warning,
            kinds: vec![],
            enabled: true,
            project_id: None,
            created_by: None,
        };
        let c = s.create_notification_channel(&new).await.unwrap();
        assert!(matches!(s.create_notification_channel(&new).await, Err(StoreError::Conflict(_))));
        assert!(c.accepts(NotificationLevel::Error, "anything"));
        assert!(!c.accepts(NotificationLevel::Info, "anything"));
        let c = s
            .update_notification_channel(
                c.id,
                &NewNotificationChannel { kinds: vec!["environment.down".into()], ..new },
            )
            .await
            .unwrap();
        assert!(c.accepts(NotificationLevel::Error, "environment.down"));
        assert!(!c.accepts(NotificationLevel::Error, "stack.deploy_failed"));
        s.set_channel_delivery(c.id, 42, "HTTP 500").await.unwrap();
        let c = s.notification_channel(c.id).await.unwrap();
        assert_eq!(
            (c.last_delivery_at, c.last_delivery_ok, c.last_error.as_str()),
            (Some(42), Some(false), "HTTP 500")
        );
        s.delete_notification_channel(c.id).await.unwrap();
        assert!(s.notification_channels().await.unwrap().is_empty());
    }
}
