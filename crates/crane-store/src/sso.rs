//! SSO allow-list (pre-authorised emails), ADR 0006.

use crane_core::model::UserId;

use crate::{Result, Store, StoreError, conflict_or};

/// A pre-authorised email.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SsoIdentity {
    pub id: i64,
    pub email_normalized: String,
    /// `None` = any provider.
    pub provider: Option<String>,
    pub user_id: UserId,
    /// Provider subject pinned at first login.
    pub subject: Option<String>,
}

type Row = (i64, String, Option<String>, i64, Option<String>);

fn from_row((id, email_normalized, provider, user_id, subject): Row) -> SsoIdentity {
    SsoIdentity { id, email_normalized, provider, user_id, subject }
}

impl Store {
    /// Pre-authorises an email (already normalised) for a user, optionally for one provider.
    pub async fn add_sso_identity(
        &self,
        email_normalized: &str,
        provider: Option<&str>,
        user_id: UserId,
    ) -> Result<SsoIdentity> {
        let row: Row = sqlx::query_as(
            "INSERT INTO sso_identities (email_normalized, provider, user_id) VALUES (?, ?, ?) \
             RETURNING id, email_normalized, provider, user_id, subject",
        )
        .bind(email_normalized)
        .bind(provider)
        .bind(user_id)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| conflict_or(e, "email already authorised"))?;
        Ok(from_row(row))
    }

    pub async fn sso_identities(&self) -> Result<Vec<SsoIdentity>> {
        let rows: Vec<Row> =
            sqlx::query_as("SELECT id, email_normalized, provider, user_id, subject FROM sso_identities ORDER BY id")
                .fetch_all(&self.pool)
                .await?;
        Ok(rows.into_iter().map(from_row).collect())
    }

    /// Entries matching any of the given normalised emails.
    pub async fn sso_identities_for(&self, emails: &[String]) -> Result<Vec<SsoIdentity>> {
        // Small lists: filter in memory to keep the query static.
        Ok(self.sso_identities().await?.into_iter().filter(|e| emails.contains(&e.email_normalized)).collect())
    }

    /// Pins the provider subject at first login (only if not pinned yet).
    pub async fn pin_sso_subject(&self, email_normalized: &str, provider: Option<&str>, subject: &str) -> Result<()> {
        sqlx::query(
            "UPDATE sso_identities SET subject = ? WHERE email_normalized = ? AND IFNULL(provider, '') = IFNULL(?, '') AND subject IS NULL",
        )
        .bind(subject)
        .bind(email_normalized)
        .bind(provider)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn delete_sso_identity(&self, id: i64) -> Result<()> {
        let r = sqlx::query("DELETE FROM sso_identities WHERE id = ?").bind(id).execute(&self.pool).await?;
        if r.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }
}

/// A stored domain or organisation rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SsoDomainRule {
    pub id: i64,
    pub provider: String,
    pub domain: Option<String>,
    pub org: Option<String>,
    /// Team the approved user joins.
    pub team_id: Option<i64>,
    pub enabled: bool,
}

/// A sign-in waiting for approval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SsoPending {
    pub id: i64,
    pub email_normalized: String,
    pub provider: String,
    pub subject: String,
    pub rule_id: i64,
    pub requested_at: i64,
    pub last_seen: i64,
}

type RuleRow = (i64, String, Option<String>, Option<String>, Option<i64>, bool);
type PendingRow = (i64, String, String, String, i64, i64, i64);

fn rule_row((id, provider, domain, org, team_id, enabled): RuleRow) -> SsoDomainRule {
    SsoDomainRule { id, provider, domain, org, team_id, enabled }
}

fn pending_row((id, email_normalized, provider, subject, rule_id, requested_at, last_seen): PendingRow) -> SsoPending {
    SsoPending { id, email_normalized, provider, subject, rule_id, requested_at, last_seen }
}

impl Store {
    pub async fn sso_domain_rules(&self) -> Result<Vec<SsoDomainRule>> {
        let rows: Vec<RuleRow> =
            sqlx::query_as("SELECT id, provider, domain, org, team_id, enabled FROM sso_domain_rules ORDER BY id")
                .fetch_all(&self.pool)
                .await?;
        Ok(rows.into_iter().map(rule_row).collect())
    }

    pub async fn sso_domain_rule(&self, id: i64) -> Result<SsoDomainRule> {
        let row: Option<RuleRow> =
            sqlx::query_as("SELECT id, provider, domain, org, team_id, enabled FROM sso_domain_rules WHERE id = ?")
                .bind(id)
                .fetch_optional(&self.pool)
                .await?;
        row.map(rule_row).ok_or(StoreError::NotFound)
    }

    /// Creates (`r.id == 0`) or replaces a rule.
    pub async fn put_sso_domain_rule(&self, r: &SsoDomainRule) -> Result<SsoDomainRule> {
        let row: RuleRow = if r.id == 0 {
            sqlx::query_as(
                "INSERT INTO sso_domain_rules (provider, domain, org, team_id, enabled) VALUES (?, ?, ?, ?, ?) \
                 RETURNING id, provider, domain, org, team_id, enabled",
            )
            .bind(&r.provider)
            .bind(&r.domain)
            .bind(&r.org)
            .bind(r.team_id)
            .bind(r.enabled)
            .fetch_one(&self.pool)
            .await?
        } else {
            sqlx::query_as(
                "UPDATE sso_domain_rules SET provider = ?, domain = ?, org = ?, team_id = ?, enabled = ? WHERE id = ? \
                 RETURNING id, provider, domain, org, team_id, enabled",
            )
            .bind(&r.provider)
            .bind(&r.domain)
            .bind(&r.org)
            .bind(r.team_id)
            .bind(r.enabled)
            .bind(r.id)
            .fetch_optional(&self.pool)
            .await?
            .ok_or(StoreError::NotFound)?
        };
        Ok(rule_row(row))
    }

    pub async fn delete_sso_domain_rule(&self, id: i64) -> Result<()> {
        let r = sqlx::query("DELETE FROM sso_domain_rules WHERE id = ?").bind(id).execute(&self.pool).await?;
        if r.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    /// Records (or refreshes) a pending request for a provider subject.
    pub async fn upsert_sso_pending(&self, email: &str, provider: &str, subject: &str, rule_id: i64) -> Result<()> {
        sqlx::query(
            "INSERT INTO sso_pending (email_normalized, provider, subject, rule_id) VALUES (?, ?, ?, ?) \
             ON CONFLICT (provider, subject) DO UPDATE SET email_normalized = excluded.email_normalized, \
             rule_id = excluded.rule_id, last_seen = unixepoch()",
        )
        .bind(email)
        .bind(provider)
        .bind(subject)
        .bind(rule_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn sso_pending(&self) -> Result<Vec<SsoPending>> {
        let rows: Vec<PendingRow> = sqlx::query_as(
            "SELECT id, email_normalized, provider, subject, rule_id, requested_at, last_seen FROM sso_pending ORDER BY id",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(pending_row).collect())
    }

    pub async fn sso_pending_one(&self, id: i64) -> Result<SsoPending> {
        let row: Option<PendingRow> = sqlx::query_as(
            "SELECT id, email_normalized, provider, subject, rule_id, requested_at, last_seen FROM sso_pending WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        row.map(pending_row).ok_or(StoreError::NotFound)
    }

    pub async fn delete_sso_pending(&self, id: i64) -> Result<()> {
        let r = sqlx::query("DELETE FROM sso_pending WHERE id = ?").bind(id).execute(&self.pool).await?;
        if r.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NewUser;
    use crane_core::model::GlobalRole;

    #[tokio::test]
    async fn allow_list_crud_and_pinning() {
        let s = Store::in_memory().await.unwrap();
        let u = s
            .create_user(NewUser { id: None, username: "ana".into(), password_hash: None, role: GlobalRole::User })
            .await
            .unwrap();
        let e = s.add_sso_identity("ana@corp.com", None, u.id).await.unwrap();
        assert!(matches!(s.add_sso_identity("ana@corp.com", None, u.id).await, Err(StoreError::Conflict(_))));
        // Same email pinned to a provider is a distinct entry.
        s.add_sso_identity("ana@corp.com", Some("github"), u.id).await.unwrap();
        s.pin_sso_subject("ana@corp.com", None, "sub-1").await.unwrap();
        s.pin_sso_subject("ana@corp.com", None, "sub-2").await.unwrap(); // ignored: already pinned
        let found = s.sso_identities_for(&["ana@corp.com".into()]).await.unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(found.iter().find(|x| x.id == e.id).unwrap().subject.as_deref(), Some("sub-1"));
        s.delete_sso_identity(e.id).await.unwrap();
        assert_eq!(s.sso_identities().await.unwrap().len(), 1);
        s.delete_user(u.id).await.unwrap();
        assert!(s.sso_identities().await.unwrap().is_empty(), "cascade on user delete");
    }

    #[tokio::test]
    async fn domain_rules_and_pending_requests() {
        let s = Store::in_memory().await.unwrap();
        let r = s
            .put_sso_domain_rule(&SsoDomainRule {
                id: 0,
                provider: "google".into(),
                domain: Some("example.com".into()),
                org: None,
                team_id: None,
                enabled: true,
            })
            .await
            .unwrap();
        s.upsert_sso_pending("ana@example.com", "google", "sub-1", r.id).await.unwrap();
        s.upsert_sso_pending("ana2@example.com", "google", "sub-1", r.id).await.unwrap();
        let p = s.sso_pending().await.unwrap();
        assert_eq!((p.len(), p[0].email_normalized.as_str()), (1, "ana2@example.com"));
        s.delete_sso_domain_rule(r.id).await.unwrap();
        assert!(s.sso_pending().await.unwrap().is_empty(), "requests go with their rule");
    }
}
