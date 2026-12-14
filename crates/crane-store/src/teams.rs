//! Teams and memberships (creation and membership upsert live in `rbac.rs`).

use crate::{Result, Store, StoreError, conflict_or};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamRecord {
    pub id: i64,
    pub name: String,
}

/// One membership; `id` is the row id, stable for the membership's lifetime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Membership {
    pub id: i64,
    pub team_id: i64,
    pub user_id: i64,
    pub leader: bool,
}

type MRow = (i64, i64, i64, bool);

fn m(r: MRow) -> Membership {
    Membership { id: r.0, team_id: r.1, user_id: r.2, leader: r.3 }
}

impl Store {
    pub async fn teams(&self) -> Result<Vec<TeamRecord>> {
        let rows: Vec<(i64, String)> =
            sqlx::query_as("SELECT id, name FROM teams ORDER BY name").fetch_all(&self.pool).await?;
        Ok(rows.into_iter().map(|(id, name)| TeamRecord { id, name }).collect())
    }

    pub async fn team(&self, id: i64) -> Result<TeamRecord> {
        let r: Option<(i64, String)> =
            sqlx::query_as("SELECT id, name FROM teams WHERE id = ?").bind(id).fetch_optional(&self.pool).await?;
        r.map(|(id, name)| TeamRecord { id, name }).ok_or(StoreError::NotFound)
    }

    pub async fn rename_team(&self, id: i64, name: &str) -> Result<()> {
        let r = sqlx::query("UPDATE teams SET name = ? WHERE id = ?")
            .bind(name)
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(|e| conflict_or(e, "team already exists"))?;
        if r.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    /// Deletes the team with its memberships and role bindings.
    pub async fn delete_team(&self, id: i64) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("DELETE FROM role_bindings WHERE subject_kind = 'team' AND subject_id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM namespace_access WHERE subject_kind = 'team' AND subject_id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        let r = sqlx::query("DELETE FROM teams WHERE id = ?").bind(id).execute(&mut *tx).await?;
        if r.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn memberships(&self) -> Result<Vec<Membership>> {
        let rows: Vec<MRow> = sqlx::query_as("SELECT rowid, team_id, user_id, leader FROM team_members ORDER BY rowid")
            .fetch_all(&self.pool)
            .await?;
        Ok(rows.into_iter().map(m).collect())
    }

    pub async fn membership(&self, id: i64) -> Result<Membership> {
        let r: Option<MRow> =
            sqlx::query_as("SELECT rowid, team_id, user_id, leader FROM team_members WHERE rowid = ?")
                .bind(id)
                .fetch_optional(&self.pool)
                .await?;
        r.map(m).ok_or(StoreError::NotFound)
    }

    pub async fn membership_of(&self, team: i64, user: i64) -> Result<Membership> {
        let r: Option<MRow> = sqlx::query_as(
            "SELECT rowid, team_id, user_id, leader FROM team_members WHERE team_id = ? AND user_id = ?",
        )
        .bind(team)
        .bind(user)
        .fetch_optional(&self.pool)
        .await?;
        r.map(m).ok_or(StoreError::NotFound)
    }

    pub async fn set_membership_leader(&self, id: i64, leader: bool) -> Result<()> {
        let r = sqlx::query("UPDATE team_members SET leader = ? WHERE rowid = ?")
            .bind(leader)
            .bind(id)
            .execute(&self.pool)
            .await?;
        if r.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub async fn delete_membership(&self, id: i64) -> Result<()> {
        let r = sqlx::query("DELETE FROM team_members WHERE rowid = ?").bind(id).execute(&self.pool).await?;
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
    async fn team_and_membership_lifecycle() {
        let s = Store::in_memory().await.unwrap();
        let u = s
            .create_user(NewUser { id: None, username: "ana".into(), password_hash: None, role: GlobalRole::User })
            .await
            .unwrap();
        let t = s.create_team("ops").await.unwrap();
        s.add_team_member(t, u.id, true).await.unwrap();
        let ms = s.memberships().await.unwrap();
        assert_eq!(ms.len(), 1);
        assert!(ms[0].leader);
        assert_eq!(s.membership_of(t, u.id).await.unwrap().id, ms[0].id);
        s.set_membership_leader(ms[0].id, false).await.unwrap();
        assert!(!s.membership(ms[0].id).await.unwrap().leader);
        let t2 = s.create_team("dev").await.unwrap();
        assert!(matches!(s.rename_team(t2, "OPS").await, Err(StoreError::Conflict(_))));
        s.rename_team(t2, "devs").await.unwrap();
        assert_eq!(s.teams().await.unwrap().iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["devs", "ops"]);
        s.delete_team(t).await.unwrap();
        assert!(s.memberships().await.unwrap().is_empty());
        assert!(matches!(s.delete_membership(99).await, Err(StoreError::NotFound)));
    }
}
