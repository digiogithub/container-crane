//! Core entities.

use serde::{Deserialize, Serialize};

pub type UserId = i64;
pub type TeamId = i64;
pub type EnvironmentId = i64;
pub type EnvironmentGroupId = i64;
pub type TagId = i64;

/// Global role of a user. Numeric values match the compatible API (`Role`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GlobalRole {
    Admin,
    User,
}

impl GlobalRole {
    pub fn compat_code(self) -> i64 {
        match self {
            GlobalRole::Admin => 1,
            GlobalRole::User => 2,
        }
    }

    pub fn from_compat_code(code: i64) -> Option<Self> {
        match code {
            1 => Some(GlobalRole::Admin),
            2 => Some(GlobalRole::User),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct User {
    pub id: UserId,
    pub username: String,
    pub role: GlobalRole,
    /// Bumped to revoke every outstanding session of the user.
    pub token_version: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Team {
    pub id: TeamId,
    pub name: String,
}

/// How the server reaches an environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnvironmentKind {
    /// Docker engine over a local unix socket or a remote TCP(+TLS) endpoint.
    Docker,
    /// Docker engine reached through an existing standard agent (ADR 0010).
    DockerAgent,
    /// Docker engine reached through an edge agent.
    DockerEdgeAgent,
    /// Kubernetes, in-cluster service account.
    KubernetesLocal,
    /// Kubernetes through an imported kubeconfig.
    KubernetesKubeconfig,
    /// Kubernetes reached through an existing standard agent.
    KubernetesAgent,
    /// Kubernetes reached through an edge agent.
    KubernetesEdgeAgent,
}

impl EnvironmentKind {
    /// Environments that expose the Docker Engine API (directly or through an agent).
    pub fn is_docker(self) -> bool {
        matches!(self, Self::Docker | Self::DockerAgent | Self::DockerEdgeAgent)
    }

    /// Environments reached through an edge agent's tunnel.
    pub fn is_edge(self) -> bool {
        matches!(self, Self::DockerEdgeAgent | Self::KubernetesEdgeAgent)
    }

    pub fn is_kubernetes(self) -> bool {
        matches!(
            self,
            Self::KubernetesLocal | Self::KubernetesKubeconfig | Self::KubernetesAgent | Self::KubernetesEdgeAgent
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Environment {
    pub id: EnvironmentId,
    pub name: String,
    pub kind: EnvironmentKind,
    /// Connection URL (`unix:///var/run/docker.sock`, `tcp://host:2376`, `https://agent:9001`, ...).
    pub url: String,
    /// Public URL used to build published-port links in the UI.
    pub public_url: Option<String>,
    pub group_id: EnvironmentGroupId,
    pub tag_ids: Vec<TagId>,
}

/// The id of the built-in "Unassigned" environment group (same as the reference product).
pub const UNASSIGNED_GROUP_ID: EnvironmentGroupId = 1;
