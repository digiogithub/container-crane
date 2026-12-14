//! Grants for the MCP management tools (ADR 0014).

use crate::{Result, Store};

/// Kind of subject a grant names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpGrantKind {
    User,
    Team,
    /// Account role: 1 administrator, 2 standard user.
    Role,
}

impl McpGrantKind {
    pub fn as_str(self) -> &'static str {
        match self {
            McpGrantKind::User => "user",
            McpGrantKind::Team => "team",
            McpGrantKind::Role => "role",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "user" => Some(McpGrantKind::User),
            "team" => Some(McpGrantKind::Team),
            "role" => Some(McpGrantKind::Role),
            _ => None,
        }
    }
}

/// One grant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpGrant {
    pub kind: McpGrantKind,
    pub subject_id: i64,
}

impl Store {
    /// Every grant, ordered by kind and id.
    pub async fn mcp_write_grants(&self) -> Result<Vec<McpGrant>> {
        let rows: Vec<(String, i64)> =
            sqlx::query_as("SELECT subject_kind, subject_id FROM mcp_write_grants ORDER BY subject_kind, subject_id")
                .fetch_all(&self.pool)
                .await?;
        Ok(rows
            .into_iter()
            .filter_map(|(k, subject_id)| McpGrantKind::parse(&k).map(|kind| McpGrant { kind, subject_id }))
            .collect())
    }

    /// Adds or removes a grant (idempotent).
    pub async fn set_mcp_write_grant(&self, kind: McpGrantKind, subject_id: i64, enabled: bool) -> Result<()> {
        if enabled {
            sqlx::query("INSERT OR IGNORE INTO mcp_write_grants (subject_kind, subject_id) VALUES (?, ?)")
                .bind(kind.as_str())
                .bind(subject_id)
                .execute(&self.pool)
                .await?;
        } else {
            sqlx::query("DELETE FROM mcp_write_grants WHERE subject_kind = ? AND subject_id = ?")
                .bind(kind.as_str())
                .bind(subject_id)
                .execute(&self.pool)
                .await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn grants_round_trip() {
        let s = Store::in_memory().await.unwrap();
        s.set_mcp_write_grant(McpGrantKind::Team, 3, true).await.unwrap();
        s.set_mcp_write_grant(McpGrantKind::Team, 3, true).await.unwrap();
        s.set_mcp_write_grant(McpGrantKind::Role, 1, true).await.unwrap();
        let g = s.mcp_write_grants().await.unwrap();
        assert_eq!(g.len(), 2);
        s.set_mcp_write_grant(McpGrantKind::Team, 3, false).await.unwrap();
        assert_eq!(s.mcp_write_grants().await.unwrap(), vec![McpGrant { kind: McpGrantKind::Role, subject_id: 1 }]);
    }
}
