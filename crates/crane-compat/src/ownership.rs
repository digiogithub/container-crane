//! `/api/resource_controls` payloads.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserAccess {
    #[serde(rename = "UserId")]
    pub user_id: i64,
    #[serde(rename = "AccessLevel")]
    pub access_level: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamAccess {
    #[serde(rename = "TeamId")]
    pub team_id: i64,
    #[serde(rename = "AccessLevel")]
    pub access_level: i64,
}

/// Resource control read model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ResourceControl {
    pub id: i64,
    pub resource_id: String,
    pub sub_resource_ids: Vec<String>,
    #[serde(rename = "Type")]
    pub kind: i64,
    pub user_accesses: Vec<UserAccess>,
    pub team_accesses: Vec<TeamAccess>,
    pub public: bool,
    pub administrators_only: bool,
    pub system: bool,
}

impl From<&crane_core::ownership::ResourceControl> for ResourceControl {
    fn from(rc: &crane_core::ownership::ResourceControl) -> Self {
        Self {
            id: rc.id,
            resource_id: rc.resource_id.clone(),
            sub_resource_ids: rc.sub_resource_ids.clone(),
            kind: rc.resource_type,
            user_accesses: rc.users.iter().map(|u| UserAccess { user_id: *u, access_level: 1 }).collect(),
            team_accesses: rc.teams.iter().map(|t| TeamAccess { team_id: *t, access_level: 1 }).collect(),
            public: rc.public,
            administrators_only: rc.administrators_only,
            system: false,
        }
    }
}

/// `POST /api/resource_controls` (keys matched case-insensitively).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct ResourceControlCreate {
    #[serde(default)]
    pub resourceid: String,
    #[serde(default, rename = "type")]
    pub kind: i64,
    #[serde(default)]
    pub public: bool,
    #[serde(default)]
    pub administratorsonly: bool,
    #[serde(default)]
    pub users: Vec<i64>,
    #[serde(default)]
    pub teams: Vec<i64>,
    #[serde(default)]
    pub subresourceids: Vec<String>,
}

/// `PUT /api/resource_controls/{id}`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct ResourceControlUpdate {
    #[serde(default)]
    pub public: bool,
    #[serde(default)]
    pub administratorsonly: bool,
    #[serde(default)]
    pub users: Vec<i64>,
    #[serde(default)]
    pub teams: Vec<i64>,
}
