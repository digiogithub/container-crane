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
}
