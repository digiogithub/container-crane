//! GitOps API shapes (`/api/gitops/*`, ADR 0017). The reference serves this API in
//! camelCase, except the nested `git` settings of a stored source (PascalCase).

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Source status code of a stored source (`portainer.SourceStatus`).
pub fn status_code(status: &str) -> i64 {
    match status {
        "healthy" => 1,
        "error" => 2,
        _ => 0,
    }
}

/// `portainer.Source`: create, update and access answers.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    pub id: i64,
    pub name: String,
    /// 1: git.
    #[serde(rename = "type")]
    pub kind: i64,
    pub git: GitSettings,
    pub interval: String,
    pub last_sync: i64,
    #[serde(rename = "ownerID")]
    pub owner_id: i64,
    pub administrators_only: bool,
    pub public: bool,
    pub user_accesses: Vec<i64>,
    pub team_accesses: Vec<i64>,
    /// 0 unknown, 1 healthy, 2 error.
    pub status: i64,
    pub status_error: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct GitSettings {
    #[serde(rename = "URL")]
    pub url: String,
    #[serde(rename = "TLSSkipVerify")]
    pub tls_skip_verify: bool,
    /// `{Username}` only: the password is never served.
    pub authentication: Option<Value>,
}

/// `sources.Source`: an entry of `GET /api/gitops/sources`.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceItem {
    pub id: i64,
    pub name: String,
    /// `git`.
    #[serde(rename = "type")]
    pub kind: String,
    pub url: String,
    pub interval: String,
    pub last_sync: i64,
    /// `unknown`, `healthy` or `error`.
    pub status: String,
    pub error: String,
    /// Workflows deployed from it.
    pub used_by: i64,
    /// Environments those workflows run on.
    pub environments: i64,
}

/// `sources.SourceDetail`: `GET /api/gitops/sources/{id}`.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceDetail {
    pub id: i64,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub url: String,
    pub interval: String,
    pub last_sync: i64,
    pub status: String,
    pub error: String,
    pub access: SourceAccess,
    pub connection: Connection,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SourceAccess {
    #[serde(default)]
    pub public: bool,
    #[serde(default)]
    pub users: Vec<i64>,
    #[serde(default)]
    pub teams: Vec<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Connection {
    /// `{username}` when the source authenticates.
    pub authentication: Option<Value>,
    pub tls_skip_verify: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct Authentication {
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
}

/// `POST /api/gitops/sources/git` and `POST /api/gitops/sources/test` body.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct SourceCreate {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub url: String,
    pub authentication: Option<Authentication>,
    #[serde(default)]
    pub tlsskipverify: bool,
    #[serde(default)]
    pub interval: String,
    #[serde(default)]
    pub administratorsonly: bool,
    #[serde(default)]
    pub public: bool,
    #[serde(default)]
    pub useraccesses: Vec<i64>,
    #[serde(default)]
    pub teamaccesses: Vec<i64>,
}

/// `PUT /api/gitops/sources/{id}` and `POST .../{id}/test` body: absent fields keep the
/// stored value; an authentication with an empty password keeps the stored password,
/// and `authentication: null` with an empty username removes it.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct SourceUpdate {
    pub name: Option<String>,
    pub url: Option<String>,
    pub authentication: Option<Authentication>,
    pub tlsskipverify: Option<bool>,
    pub interval: Option<String>,
}

/// `sources.ConnectionTestResult`.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct TestResult {
    pub success: bool,
    pub error: String,
}

/// `workflows.StatusSummary`.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct StatusSummary {
    pub healthy: i64,
    pub syncing: i64,
    pub error: i64,
    pub paused: i64,
    pub unknown: i64,
}

impl StatusSummary {
    pub fn add(&mut self, status: &str) {
        match status {
            "healthy" => self.healthy += 1,
            "syncing" => self.syncing += 1,
            "error" => self.error += 1,
            "paused" => self.paused += 1,
            _ => self.unknown += 1,
        }
    }
}

/// `workflows.WorkflowPhaseStatus`.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Phase {
    pub status: String,
    pub error: String,
}

/// `workflows.WorkflowStatusObject`.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct WorkflowStatus {
    pub source: Phase,
    pub artifact: Phase,
    pub target: Phase,
}

impl WorkflowStatus {
    /// The worst phase: error > syncing > paused > unknown > healthy.
    pub fn overall(&self) -> &str {
        const ORDER: [&str; 5] = ["error", "syncing", "paused", "unknown", "healthy"];
        let phases = [&self.source.status, &self.artifact.status, &self.target.status];
        ORDER.into_iter().find(|o| phases.iter().any(|p| p.as_str() == *o)).unwrap_or("unknown")
    }
}

/// `workflows.Target`.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    pub endpoint_id: i64,
    pub namespace: String,
    pub edge_group_ids: Vec<i64>,
    pub resolved_endpoint_ids: Vec<i64>,
}

/// `workflows.ArtifactFileDetail`.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactFile {
    pub source_id: i64,
    pub path: String,
    pub path_status: String,
    pub path_error: String,
    #[serde(rename = "ref")]
    pub reference: String,
    pub ref_status: String,
    pub ref_error: String,
    /// Commit deployed.
    pub hash: String,
}

/// `workflows.ArtifactDetail`.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Artifact {
    pub id: i64,
    pub name: String,
    /// `stack`.
    #[serde(rename = "type")]
    pub kind: String,
    /// `dockerStandalone`, `dockerSwarm` or `kubernetes`.
    pub platform: String,
    pub target: Target,
    pub status: WorkflowStatus,
    pub files: Vec<ArtifactFile>,
    pub auto_update: Option<Value>,
    pub creation_date: i64,
    pub last_sync_date: i64,
}

/// `workflows.Workflow`: one per Git stack.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Workflow {
    pub id: i64,
    pub name: String,
    pub status: WorkflowStatus,
    pub artifacts: Vec<Artifact>,
    pub creation_date: i64,
    pub last_sync_date: i64,
}

/// `sources.Workflow`: an entry of `GET /api/gitops/sources/{id}/workflows`.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceWorkflow {
    pub id: i64,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub platform: String,
    pub source_id: i64,
    pub target: Target,
    pub status: WorkflowStatus,
    /// `gittypes.RepoConfig` of the stack.
    pub git_config: Value,
    pub creation_date: i64,
    pub last_sync_date: i64,
}

/// `POST /api/gitops/repo/file/preview` body.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct FilePreview {
    #[serde(default)]
    pub repository: String,
    #[serde(default)]
    pub reference: String,
    #[serde(default)]
    pub targetfile: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub tlsskipverify: bool,
    /// Use the stored source's repository and credentials.
    #[serde(default)]
    pub sourceid: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worst_phase_wins() {
        let p = |s: &str| Phase { status: s.into(), error: String::new() };
        let w = WorkflowStatus { source: p("healthy"), artifact: p("paused"), target: p("unknown") };
        assert_eq!(w.overall(), "paused");
        let w = WorkflowStatus { source: p("error"), artifact: p("syncing"), target: p("healthy") };
        assert_eq!(w.overall(), "error");
        let w = WorkflowStatus { source: p("healthy"), artifact: p("healthy"), target: p("healthy") };
        assert_eq!(w.overall(), "healthy");
    }

    #[test]
    fn source_shape() {
        let s = Source { id: 1, kind: 1, owner_id: 2, ..Default::default() };
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!((&v["ownerID"], &v["type"], &v["git"]["URL"]), (&2.into(), &1.into(), &"".into()));
        assert!(v.get("administratorsOnly").is_some() && v.get("statusError").is_some());
    }
}
