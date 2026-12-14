//! Stacks.

use serde::{Deserialize, Serialize};

/// `{name, value}` pair (lowercase inside, as in the reference API).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Pair {
    pub name: String,
    #[serde(default)]
    pub value: String,
}

/// Stack read model.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct Stack {
    pub id: i64,
    pub name: String,
    #[serde(rename = "Type")]
    pub kind: i64,
    pub endpoint_id: i64,
    pub swarm_id: String,
    pub entry_point: String,
    pub env: Vec<Pair>,
    pub status: i64,
    pub project_path: String,
    pub creation_date: i64,
    pub created_by: String,
    pub update_date: i64,
    pub updated_by: String,
    pub namespace: String,
    pub resource_control: Option<serde_json::Value>,
    pub git_config: Option<serde_json::Value>,
    pub auto_update: Option<serde_json::Value>,
    pub webhook: String,
}

/// Create-from-string payload (standalone, swarm and legacy). Parse case-insensitively.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct StackCreateString {
    #[serde(default)]
    pub name: String,
    /// Kubernetes payloads use `StackName`.
    #[serde(default)]
    pub stackname: String,
    #[serde(default)]
    pub stackfilecontent: String,
    #[serde(default)]
    pub env: Vec<Pair>,
    #[serde(default)]
    pub swarmid: Option<String>,
    #[serde(default)]
    pub namespace: Option<String>,
}

/// Update payload (`PUT /api/stacks/{id}`).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct StackUpdate {
    #[serde(default)]
    pub stackfilecontent: Option<String>,
    #[serde(default)]
    pub env: Option<Vec<Pair>>,
    #[serde(default)]
    pub prune: bool,
    #[serde(default)]
    pub pullimage: bool,
    #[serde(default)]
    pub repullimageandredeploy: bool,
}

/// `GET /api/stacks/{id}/file` response.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct StackFile {
    pub stack_file_content: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_action_payload_parses() {
        // Shape sent by a popular CI action (camelCase, lowercase env entries).
        let p: StackCreateString = crate::input::parse(
            br#"{"name":"web","stackFileContent":"services: {}","swarmID":"s","env":[{"name":"A","value":"1"}]}"#,
        )
        .unwrap();
        assert_eq!((p.name.as_str(), p.swarmid.as_deref(), p.env.len()), ("web", Some("s"), 1));
    }

    #[test]
    fn update_payload_parses_pascal_case() {
        let p: StackUpdate =
            crate::input::parse(br#"{"StackFileContent":"x","Env":[],"Prune":true,"PullImage":true}"#).unwrap();
        assert!(p.prune && p.pullimage);
        assert_eq!(p.stackfilecontent.as_deref(), Some("x"));
    }
}
