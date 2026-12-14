//! Role bindings and team membership (ADR 0007).

use crane_core::model::{TeamId, UserId};
use crane_core::rbac::{BuiltinRole, RoleBinding, Scope, Subject};

use crate::{Result, Store, StoreError, conflict_or};

type Row = (i64, String, i64, String, i64, i64);

fn from_row((id, sk, sid, sc, scid, role): Row) -> Result<(i64, RoleBinding)> {
    let subject = match sk.as_str() {
        "user" => Subject::User(sid),
        "team" => Subject::Team(sid),
        _ => return Err(StoreError::Invalid(format!("subject kind {sk}"))),
    };
    let scope = match sc.as_str() {
        "environment" => Scope::Environment(scid),
        "environment_group" => Scope::EnvironmentGroup(scid),
        _ => return Err(StoreError::Invalid(format!("scope kind {sc}"))),
    };
    let role = BuiltinRole::from_id(role).ok_or_else(|| StoreError::Invalid(format!("role {role}")))?;
    Ok((id, RoleBinding { subject, scope, role }))
}

fn subject_parts(s: Subject) -> (&'static str, i64) {
    match s {
        Subject::User(id) => ("user", id),
        Subject::Team(id) => ("team", id),
    }
}

fn scope_parts(s: Scope) -> (&'static str, i64) {
    match s {
        Scope::Environment(id) => ("environment", id),
        Scope::EnvironmentGroup(id) => ("environment_group", id),
    }
}

impl Store {
    /// Creates or replaces the binding of a subject on a scope.
    pub async fn put_role_binding(&self, b: RoleBinding) -> Result<i64> {
        let (sk, sid) = subject_parts(b.subject);
        let (sc, scid) = scope_parts(b.scope);
        let (id,): (i64,) = sqlx::query_as(
            "INSERT INTO role_bindings (subject_kind, subject_id, scope_kind, scope_id, role_id) VALUES (?, ?, ?, ?, ?) \
             ON CONFLICT(subject_kind, subject_id, scope_kind, scope_id) DO UPDATE SET role_id = excluded.role_id \
             RETURNING id",
        )
        .bind(sk)
        .bind(sid)
        .bind(sc)
        .bind(scid)
        .bind(b.role.id())
        .fetch_one(&self.pool)
        .await?;
        Ok(id)
    }

    /// Replaces, in one transaction, the bindings of one subject kind (`user` or
    /// `team`, from the subjects given) on `scope` with `bindings`.
    pub async fn replace_scope_bindings(
        &self,
        scope: Scope,
        teams: bool,
        bindings: &[(i64, BuiltinRole)],
    ) -> Result<()> {
        let (sc, scid) = scope_parts(scope);
        let sk = if teams { "team" } else { "user" };
        let mut tx = self.pool.begin().await?;
        sqlx::query("DELETE FROM role_bindings WHERE scope_kind = ? AND scope_id = ? AND subject_kind = ?")
            .bind(sc)
            .bind(scid)
            .bind(sk)
            .execute(&mut *tx)
            .await?;
        for (sid, role) in bindings {
            sqlx::query(
                "INSERT INTO role_bindings (subject_kind, subject_id, scope_kind, scope_id, role_id) VALUES (?, ?, ?, ?, ?)",
            )
            .bind(sk)
            .bind(sid)
            .bind(sc)
            .bind(scid)
            .bind(role.id())
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn delete_role_binding(&self, id: i64) -> Result<()> {
        let r = sqlx::query("DELETE FROM role_bindings WHERE id = ?").bind(id).execute(&self.pool).await?;
        if r.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub async fn role_bindings(&self) -> Result<Vec<(i64, RoleBinding)>> {
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT id, subject_kind, subject_id, scope_kind, scope_id, role_id FROM role_bindings ORDER BY id",
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(from_row).collect()
    }

    /// Bindings that can apply to a user (direct or through the given teams).
    pub async fn role_bindings_for(&self, user: UserId, teams: &[TeamId]) -> Result<Vec<RoleBinding>> {
        Ok(self
            .role_bindings()
            .await?
            .into_iter()
            .map(|(_, b)| b)
            .filter(|b| match b.subject {
                Subject::User(id) => id == user,
                Subject::Team(id) => teams.contains(&id),
            })
            .collect())
    }

    pub async fn create_team(&self, name: &str) -> Result<TeamId> {
        let (id,): (i64,) = sqlx::query_as("INSERT INTO teams (name) VALUES (?) RETURNING id")
            .bind(name)
            .fetch_one(&self.pool)
            .await
            .map_err(|e| conflict_or(e, "team already exists"))?;
        Ok(id)
    }

    pub async fn add_team_member(&self, team: TeamId, user: UserId, leader: bool) -> Result<()> {
        sqlx::query(
            "INSERT INTO team_members (team_id, user_id, leader) VALUES (?, ?, ?) \
             ON CONFLICT(team_id, user_id) DO UPDATE SET leader = excluded.leader",
        )
        .bind(team)
        .bind(user)
        .bind(leader)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NewUser;
    use crane_core::model::GlobalRole;

    #[tokio::test]
    async fn bindings_round_trip_and_filtering() {
        let s = Store::in_memory().await.unwrap();
        let u = s
            .create_user(NewUser { id: None, username: "u".into(), password_hash: None, role: GlobalRole::User })
            .await
            .unwrap();
        let t = s.create_team("devs").await.unwrap();
        s.add_team_member(t, u.id, false).await.unwrap();
        assert_eq!(s.teams_of(u.id).await.unwrap(), vec![t]);
        let b1 =
            RoleBinding { subject: Subject::User(u.id), scope: Scope::Environment(1), role: BuiltinRole::ReadOnlyUser };
        let id = s.put_role_binding(b1).await.unwrap();
        // Same subject+scope replaces the role.
        let id2 = s.put_role_binding(RoleBinding { role: BuiltinRole::Operator, ..b1 }).await.unwrap();
        assert_eq!(id, id2);
        s.put_role_binding(RoleBinding {
            subject: Subject::Team(t),
            scope: Scope::EnvironmentGroup(1),
            role: BuiltinRole::Helpdesk,
        })
        .await
        .unwrap();
        s.put_role_binding(RoleBinding { subject: Subject::User(999), ..b1 }).await.unwrap();
        let mine = s.role_bindings_for(u.id, &[t]).await.unwrap();
        assert_eq!(mine.len(), 2);
        assert!(mine.iter().any(|b| b.role == BuiltinRole::Operator));
        s.delete_role_binding(id).await.unwrap();
        assert_eq!(s.role_bindings_for(u.id, &[t]).await.unwrap().len(), 1);
    }
}
