//! Teams and team memberships.

use serde::{Deserialize, Serialize};

/// Membership roles.
pub mod membership_role {
    pub const LEADER: i64 = 1;
    pub const MEMBER: i64 = 2;
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct Team {
    pub id: i64,
    pub name: String,
}

/// `POST /api/teams`. Parse case-insensitively.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct TeamCreatePayload {
    pub name: String,
    #[serde(default)]
    pub teamleaders: Vec<i64>,
}

/// `PUT /api/teams/{id}`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct TeamUpdatePayload {
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TeamMembership {
    #[serde(rename = "Id")]
    pub id: i64,
    #[serde(rename = "UserID")]
    pub user_id: i64,
    #[serde(rename = "TeamID")]
    pub team_id: i64,
    #[serde(rename = "Role")]
    pub role: i64,
}

/// `POST /api/team_memberships` and `PUT /api/team_memberships/{id}`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct MembershipPayload {
    pub userid: i64,
    pub teamid: i64,
    pub role: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes() {
        let p: MembershipPayload = crate::input::parse(br#"{"UserID":3,"TeamID":1,"Role":2}"#).unwrap();
        assert_eq!((p.userid, p.teamid, p.role), (3, 1, 2));
        let t: TeamCreatePayload = crate::input::parse(br#"{"Name":"ops","TeamLeaders":[2]}"#).unwrap();
        assert_eq!(t.teamleaders, [2]);
        let out = serde_json::to_value(TeamMembership { id: 1, user_id: 3, team_id: 1, role: 2 }).unwrap();
        assert_eq!(out, serde_json::json!({"Id":1,"UserID":3,"TeamID":1,"Role":2}));
    }
}
