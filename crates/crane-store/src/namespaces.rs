//! Kubernetes namespace access lists.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::{Result, Store};

/// Who may use one namespace.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NamespaceAccess {
    #[serde(default)]
    pub users: Vec<i64>,
    #[serde(default)]
    pub teams: Vec<i64>,
}

impl Store {
    /// Replaces the access list of one namespace.
    pub async fn set_namespace_access(&self, env: i64, namespace: &str, a: &NamespaceAccess) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("DELETE FROM namespace_access WHERE environment_id = ? AND namespace = ?")
            .bind(env)
            .bind(namespace)
            .execute(&mut *tx)
            .await?;
        for (kind, ids) in [("user", &a.users), ("team", &a.teams)] {
            for id in ids {
                sqlx::query(
                    "INSERT OR IGNORE INTO namespace_access (environment_id, namespace, subject_kind, subject_id) \
                     VALUES (?, ?, ?, ?)",
                )
                .bind(env)
                .bind(namespace)
                .bind(kind)
                .bind(id)
                .execute(&mut *tx)
                .await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn namespace_access(&self, env: i64, namespace: &str) -> Result<NamespaceAccess> {
        let rows: Vec<(String, i64)> = sqlx::query_as(
            "SELECT subject_kind, subject_id FROM namespace_access WHERE environment_id = ? AND namespace = ? \
             ORDER BY subject_kind, subject_id",
        )
        .bind(env)
        .bind(namespace)
        .fetch_all(&self.pool)
        .await?;
        let mut a = NamespaceAccess::default();
        for (k, id) in rows {
            if k == "user" { a.users.push(id) } else { a.teams.push(id) }
        }
        Ok(a)
    }

    /// Namespaces of `env` granted to the user directly or through one of `teams`.
    pub async fn namespaces_for(&self, env: i64, user: i64, teams: &[i64]) -> Result<BTreeSet<String>> {
        let rows: Vec<(String, String, i64)> =
            sqlx::query_as("SELECT namespace, subject_kind, subject_id FROM namespace_access WHERE environment_id = ?")
                .bind(env)
                .fetch_all(&self.pool)
                .await?;
        Ok(rows
            .into_iter()
            .filter(|(_, k, id)| (k == "user" && *id == user) || (k == "team" && teams.contains(id)))
            .map(|(ns, _, _)| ns)
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NewEnvironment;
    use crane_core::model::EnvironmentKind;

    #[tokio::test]
    async fn grants_by_user_and_team() {
        let s = Store::in_memory().await.unwrap();
        let e = s
            .create_environment(NewEnvironment {
                id: None,
                name: "k".into(),
                kind: EnvironmentKind::KubernetesLocal,
                url: "https://k".into(),
                public_url: None,
                group_id: 1,
                tag_ids: vec![],
            })
            .await
            .unwrap();
        s.set_namespace_access(e.id, "a", &NamespaceAccess { users: vec![2], teams: vec![] }).await.unwrap();
        s.set_namespace_access(e.id, "b", &NamespaceAccess { users: vec![], teams: vec![9] }).await.unwrap();
        assert_eq!(s.namespaces_for(e.id, 2, &[]).await.unwrap().into_iter().collect::<Vec<_>>(), ["a"]);
        assert_eq!(s.namespaces_for(e.id, 2, &[9]).await.unwrap().len(), 2);
        assert!(s.namespaces_for(e.id, 3, &[]).await.unwrap().is_empty());
        s.set_namespace_access(e.id, "a", &NamespaceAccess::default()).await.unwrap();
        assert!(s.namespace_access(e.id, "a").await.unwrap().users.is_empty());
    }
}
