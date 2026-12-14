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
    /// Compose and Swarm stacks: a UUID that redeploys the stack (re-pulling its images)
    /// when `POST /api/stacks/webhooks/{uuid}` is called.
    #[serde(default)]
    pub webhook: Option<String>,
}

/// `POST /api/stacks/create/kubernetes/url` payload. Parse case-insensitively.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct StackCreateUrl {
    #[serde(default)]
    pub stackname: String,
    #[serde(default)]
    pub namespace: Option<String>,
    #[serde(default)]
    pub manifesturl: String,
    #[serde(default)]
    pub composeformat: bool,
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
    /// Compose and Swarm stacks not deployed from git: sets (UUID) or clears (`""`) the
    /// stack webhook; absent leaves it unchanged.
    #[serde(default)]
    pub webhook: Option<String>,
}

/// `AutoUpdate` settings of git stacks.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct AutoUpdatePayload {
    #[serde(default)]
    pub interval: String,
    #[serde(default)]
    pub webhook: String,
    #[serde(default)]
    pub forcepullimage: bool,
    #[serde(default)]
    pub forceupdate: bool,
}

/// `POST /api/stacks/create/{standalone,kubernetes}/repository` body.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct StackCreateRepository {
    #[serde(default)]
    pub name: String,
    /// Swarm stacks: checked against the environment's Swarm when given.
    #[serde(default)]
    pub swarmid: Option<String>,
    #[serde(default)]
    pub stackname: String,
    #[serde(default)]
    pub namespace: Option<String>,
    #[serde(default)]
    pub repositoryurl: String,
    #[serde(default)]
    pub repositoryreferencename: String,
    /// Compose file path (standalone).
    #[serde(default)]
    pub composefile: String,
    /// Manifest path (kubernetes).
    #[serde(default)]
    pub manifestfile: String,
    /// Older clients' name for the file path.
    #[serde(default)]
    pub repositoryfilepath: String,
    #[serde(default)]
    pub additionalfiles: Vec<String>,
    #[serde(default)]
    pub repositoryauthentication: bool,
    #[serde(default)]
    pub repositoryusername: String,
    #[serde(default)]
    pub repositorypassword: String,
    #[serde(default)]
    pub env: Vec<Pair>,
    #[serde(default)]
    pub autoupdate: Option<AutoUpdatePayload>,
    #[serde(default)]
    pub tlsskipverify: bool,
}

/// `PUT /api/stacks/{id}/git/redeploy` and `POST /api/stacks/{id}/git` body.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct StackGitUpdate {
    #[serde(default)]
    pub repositoryreferencename: Option<String>,
    #[serde(default)]
    pub repositoryauthentication: Option<bool>,
    #[serde(default)]
    pub repositoryusername: Option<String>,
    #[serde(default)]
    pub repositorypassword: Option<String>,
    #[serde(default)]
    pub env: Option<Vec<Pair>>,
    #[serde(default)]
    pub autoupdate: Option<AutoUpdatePayload>,
    #[serde(default)]
    pub tlsskipverify: Option<bool>,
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
    fn repository_payload_parses() {
        let p: StackCreateRepository = crate::input::parse(
            br#"{"Name":"web","RepositoryURL":"https://g/r.git","RepositoryReferenceName":"refs/heads/main","ComposeFile":"c.yml","AutoUpdate":{"Interval":"5m","Webhook":"u","ForcePullImage":true}}"#,
        )
        .unwrap();
        let au = p.autoupdate.unwrap();
        assert_eq!((p.composefile.as_str(), au.interval.as_str(), au.forcepullimage), ("c.yml", "5m", true));
    }

    #[test]
    fn update_payload_parses_pascal_case() {
        let p: StackUpdate =
            crate::input::parse(br#"{"StackFileContent":"x","Env":[],"Prune":true,"PullImage":true}"#).unwrap();
        assert!(p.prune && p.pullimage);
        assert_eq!(p.stackfilecontent.as_deref(), Some("x"));
    }
}
