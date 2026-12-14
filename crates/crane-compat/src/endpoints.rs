//! Environments ("endpoints" in the compatible API).

use serde::{Deserialize, Serialize};

/// `EndpointType` values of the compatible API.
pub mod endpoint_type {
    pub const DOCKER: i64 = 1;
    pub const AGENT_ON_DOCKER: i64 = 2;
    pub const AZURE: i64 = 3;
    pub const EDGE_AGENT_ON_DOCKER: i64 = 4;
    pub const KUBERNETES_LOCAL: i64 = 5;
    pub const AGENT_ON_KUBERNETES: i64 = 6;
    pub const EDGE_AGENT_ON_KUBERNETES: i64 = 7;
}

/// `EndpointStatus`: 1 up, 2 down.
pub mod endpoint_status {
    pub const UP: i64 = 1;
    pub const DOWN: i64 = 2;
}

/// Environment read model (subset used by clients; unknown fields are omitted).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct Endpoint {
    pub id: i64,
    pub name: String,
    #[serde(rename = "Type")]
    pub kind: i64,
    #[serde(rename = "URL")]
    pub url: String,
    #[serde(rename = "PublicURL")]
    pub public_url: String,
    pub group_id: i64,
    pub tag_ids: Vec<i64>,
    pub status: i64,
    pub snapshots: Vec<serde_json::Value>,
    pub user_access_policies: serde_json::Map<String, serde_json::Value>,
    pub team_access_policies: serde_json::Map<String, serde_json::Value>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_field_names() {
        let e = Endpoint {
            id: 1,
            name: "local".into(),
            kind: endpoint_type::DOCKER,
            url: "unix:///var/run/docker.sock".into(),
            public_url: String::new(),
            group_id: 1,
            tag_ids: vec![],
            status: endpoint_status::UP,
            snapshots: vec![],
            user_access_policies: Default::default(),
            team_access_policies: Default::default(),
        };
        let v = serde_json::to_value(&e).unwrap();
        for k in ["Id", "Name", "Type", "URL", "PublicURL", "GroupId", "TagIds", "Status", "UserAccessPolicies"] {
            assert!(v.get(k).is_some(), "missing {k}");
        }
    }
}
