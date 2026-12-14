//! Users.

use crane_core::model::{GlobalRole, User, UserId};

use crate::{Result, Store, StoreError, conflict_or};

/// A user row including its password hash (never serialised to clients).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserRecord {
    pub user: User,
    pub password_hash: Option<String>,
}

/// Input for [`Store::create_user`].
#[derive(Debug, Clone)]
pub struct NewUser {
    /// Explicit id (imports preserve ids); `None` allocates the next one.
    pub id: Option<UserId>,
    pub username: String,
    pub password_hash: Option<String>,
    pub role: GlobalRole,
}

type Row = (i64, String, Option<String>, i64, i64);

fn from_row((id, username, password_hash, role, token_version): Row) -> Result<UserRecord> {
    let role = GlobalRole::from_compat_code(role).ok_or_else(|| StoreError::Invalid(format!("role {role}")))?;
    Ok(UserRecord { user: User { id, username, role, token_version }, password_hash })
}

impl Store {
    pub async fn create_user(&self, u: NewUser) -> Result<User> {
        let id: (i64,) =
            sqlx::query_as("INSERT INTO users (id, username, password_hash, role) VALUES (?, ?, ?, ?) RETURNING id")
                .bind(u.id)
                .bind(&u.username)
                .bind(&u.password_hash)
                .bind(u.role.compat_code())
                .fetch_one(&self.pool)
                .await
                .map_err(|e| conflict_or(e, "username already exists"))?;
        Ok(User { id: id.0, username: u.username, role: u.role, token_version: 0 })
    }

    pub async fn user(&self, id: UserId) -> Result<UserRecord> {
        let row: Option<Row> =
            sqlx::query_as("SELECT id, username, password_hash, role, token_version FROM users WHERE id = ?")
                .bind(id)
                .fetch_optional(&self.pool)
                .await?;
        from_row(row.ok_or(StoreError::NotFound)?)
    }

    pub async fn user_by_username(&self, username: &str) -> Result<UserRecord> {
        let row: Option<Row> =
            sqlx::query_as("SELECT id, username, password_hash, role, token_version FROM users WHERE username = ?")
                .bind(username)
                .fetch_optional(&self.pool)
                .await?;
        from_row(row.ok_or(StoreError::NotFound)?)
    }

    pub async fn users(&self) -> Result<Vec<User>> {
        let rows: Vec<Row> =
            sqlx::query_as("SELECT id, username, password_hash, role, token_version FROM users ORDER BY id")
                .fetch_all(&self.pool)
                .await?;
        rows.into_iter().map(|r| from_row(r).map(|r| r.user)).collect()
    }

    pub async fn count_admins(&self) -> Result<i64> {
        let n: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM users WHERE role = 1").fetch_one(&self.pool).await?;
        Ok(n.0)
    }

    /// Replaces the password hash and revokes existing sessions.
    pub async fn set_password_hash(&self, id: UserId, hash: &str) -> Result<()> {
        let r = sqlx::query("UPDATE users SET password_hash = ?, token_version = token_version + 1 WHERE id = ?")
            .bind(hash)
            .bind(id)
            .execute(&self.pool)
            .await?;
        if r.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    /// Replaces the password hash without revoking sessions (transparent re-hash of a
    /// legacy hash after a successful login).
    pub async fn replace_password_hash_keep_sessions(&self, id: UserId, hash: &str) -> Result<()> {
        sqlx::query("UPDATE users SET password_hash = ? WHERE id = ?").bind(hash).bind(id).execute(&self.pool).await?;
        Ok(())
    }

    /// Revokes every session of the user; returns the new token version.
    pub async fn bump_token_version(&self, id: UserId) -> Result<i64> {
        let v: Option<(i64,)> =
            sqlx::query_as("UPDATE users SET token_version = token_version + 1 WHERE id = ? RETURNING token_version")
                .bind(id)
                .fetch_optional(&self.pool)
                .await?;
        Ok(v.ok_or(StoreError::NotFound)?.0)
    }

    /// Renames a user and/or changes their role; a role change revokes their sessions.
    pub async fn update_user(&self, id: UserId, username: Option<&str>, role: Option<GlobalRole>) -> Result<()> {
        if let Some(name) = username {
            sqlx::query("UPDATE users SET username = ? WHERE id = ?")
                .bind(name)
                .bind(id)
                .execute(&self.pool)
                .await
                .map_err(|e| conflict_or(e, "username already exists"))?;
        }
        if let Some(role) = role {
            sqlx::query("UPDATE users SET role = ?, token_version = token_version + 1 WHERE id = ? AND role != ?")
                .bind(role.compat_code())
                .bind(id)
                .bind(role.compat_code())
                .execute(&self.pool)
                .await?;
        }
        Ok(())
    }

    pub async fn delete_user(&self, id: UserId) -> Result<()> {
        let r = sqlx::query("DELETE FROM users WHERE id = ?").bind(id).execute(&self.pool).await?;
        if r.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new(name: &str, role: GlobalRole) -> NewUser {
        NewUser { id: None, username: name.into(), password_hash: Some("h".into()), role }
    }

    #[tokio::test]
    async fn create_and_fetch() {
        let s = Store::in_memory().await.unwrap();
        let u = s.create_user(new("admin", GlobalRole::Admin)).await.unwrap();
        assert_eq!(u.id, 1);
        let r = s.user_by_username("ADMIN").await.unwrap();
        assert_eq!(r.user, u);
        assert_eq!(r.password_hash.as_deref(), Some("h"));
        assert_eq!(s.count_admins().await.unwrap(), 1);
    }

    #[tokio::test]
    async fn duplicate_username_is_conflict() {
        let s = Store::in_memory().await.unwrap();
        s.create_user(new("bob", GlobalRole::User)).await.unwrap();
        assert!(matches!(s.create_user(new("Bob", GlobalRole::User)).await, Err(StoreError::Conflict(_))));
    }

    #[tokio::test]
    async fn explicit_ids_are_preserved_and_allocation_continues() {
        let s = Store::in_memory().await.unwrap();
        let mut n = new("imported", GlobalRole::User);
        n.id = Some(42);
        assert_eq!(s.create_user(n).await.unwrap().id, 42);
        assert_eq!(s.create_user(new("next", GlobalRole::User)).await.unwrap().id, 43);
    }

    #[tokio::test]
    async fn password_change_revokes_sessions() {
        let s = Store::in_memory().await.unwrap();
        let u = s.create_user(new("bob", GlobalRole::User)).await.unwrap();
        s.set_password_hash(u.id, "new").await.unwrap();
        let r = s.user(u.id).await.unwrap();
        assert_eq!(r.user.token_version, 1);
        assert_eq!(s.bump_token_version(u.id).await.unwrap(), 2);
        assert!(matches!(s.user(999).await, Err(StoreError::NotFound)));
    }
}
