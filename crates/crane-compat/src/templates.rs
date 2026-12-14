//! `/api/custom_templates` and `/api/templates` payloads.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Custom template read model.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct CustomTemplate {
    pub id: i64,
    pub title: String,
    pub description: String,
    pub project_path: String,
    pub entry_point: String,
    pub created_by_user_id: i64,
    pub note: String,
    pub platform: i64,
    pub logo: String,
    #[serde(rename = "Type")]
    pub kind: i64,
    pub resource_control: Option<Value>,
    pub variables: Value,
    pub git_config: Option<Value>,
    pub is_compose_format: bool,
    pub edge_template: bool,
}

/// Fields shared by every create/update body (keys matched case-insensitively).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct CustomTemplateInput {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub logo: String,
    #[serde(default)]
    pub platform: Option<i64>,
    #[serde(default, rename = "type")]
    pub kind: i64,
    #[serde(default)]
    pub variables: Option<Value>,
    #[serde(default)]
    pub iscomposeformat: bool,
    #[serde(default)]
    pub edgetemplate: bool,
    /// String method and updates of non-Git templates.
    #[serde(default)]
    pub filecontent: String,
    // Repository method (and updates of Git templates).
    #[serde(default)]
    pub repositoryurl: String,
    #[serde(default)]
    pub repositoryreferencename: String,
    #[serde(default)]
    pub repositoryauthentication: bool,
    #[serde(default)]
    pub repositoryusername: String,
    #[serde(default)]
    pub repositorypassword: String,
    #[serde(default)]
    pub composefilepathinrepository: String,
    #[serde(default)]
    pub tlsskipverify: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct FileContent {
    pub file_content: String,
}
