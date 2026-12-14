//! Environment groups, tags and environment updates.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Tag {
    #[serde(rename = "ID")]
    pub id: i64,
    #[serde(rename = "Name")]
    pub name: String,
    /// Environment ids carrying the tag, as `{"<id>": true}`.
    #[serde(rename = "Endpoints")]
    pub endpoints: BTreeMap<String, bool>,
    #[serde(rename = "EndpointGroups")]
    pub endpoint_groups: BTreeMap<String, bool>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct TagCreatePayload {
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct EndpointGroup {
    pub id: i64,
    pub name: String,
    pub description: String,
    pub tag_ids: Vec<i64>,
    pub user_access_policies: BTreeMap<String, serde_json::Value>,
    pub team_access_policies: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct GroupCreatePayload {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub tagids: Vec<i64>,
    #[serde(default)]
    pub associatedendpoints: Vec<i64>,
}

/// `{"<user or team id>": {"RoleId": n}}` (after case folding: `roleid`).
pub type AccessPolicies = BTreeMap<String, serde_json::Value>;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct GroupUpdatePayload {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub tagids: Option<Vec<i64>>,
    #[serde(default)]
    pub useraccesspolicies: Option<AccessPolicies>,
    #[serde(default)]
    pub teamaccesspolicies: Option<AccessPolicies>,
}

/// `PUT /api/endpoints/{id}` (subset: the fields that do not need re-validation of
/// credentials).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct EndpointUpdatePayload {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub publicurl: Option<String>,
    #[serde(default)]
    pub groupid: Option<i64>,
    #[serde(default)]
    pub tagids: Option<Vec<i64>>,
    #[serde(default)]
    pub useraccesspolicies: Option<AccessPolicies>,
    #[serde(default)]
    pub teamaccesspolicies: Option<AccessPolicies>,
    /// TLS to a Docker API: files come from `/api/upload/tls/*?folder=<id>`.
    #[serde(default)]
    pub tls: Option<bool>,
    #[serde(default)]
    pub tlsskipverify: Option<bool>,
    #[serde(default)]
    pub tlsskipclientverify: Option<bool>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payloads_parse_any_case() {
        let g: GroupCreatePayload =
            crate::input::parse(br#"{"Name":"edge","TagIDs":[1],"AssociatedEndpoints":[3,4]}"#).unwrap();
        assert_eq!((g.tagids, g.associatedendpoints), (vec![1], vec![3, 4]));
        let e: EndpointUpdatePayload = crate::input::parse(br#"{"PublicURL":"h","GroupID":2,"TagIds":[]}"#).unwrap();
        assert_eq!((e.publicurl.as_deref(), e.groupid, e.tagids), (Some("h"), Some(2), Some(vec![])));
        let t = Tag {
            id: 1,
            name: "prod".into(),
            endpoints: [("3".into(), true)].into(),
            endpoint_groups: BTreeMap::new(),
        };
        assert_eq!(serde_json::to_value(t).unwrap()["Endpoints"]["3"], true);
    }
}
