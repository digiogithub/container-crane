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
    pub security_settings: SecuritySettings,
    #[serde(rename = "EnableGPUManagement")]
    pub enable_gpu_management: bool,
    pub gpus: Vec<serde_json::Value>,
    #[serde(flatten)]
    pub edge: EdgeFields,
}

/// Edge fields of an environment (empty for other kinds).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase", default)]
pub struct EdgeFields {
    /// Identifier of the agent associated on its first poll.
    #[serde(rename = "EdgeID")]
    pub edge_id: String,
    /// Key the agent is started with.
    pub edge_key: String,
    /// Seconds between polls.
    pub edge_checkin_interval: i64,
    /// Unix time of the last poll (0: never).
    pub last_check_in_date: i64,
    /// Whether the agent polled recently (within twice its interval plus 20 seconds).
    pub heartbeat: bool,
    /// Async mode and its intervals.
    pub edge: EdgeSettings,
    /// Not served: whether this is an edge environment (for filters).
    #[serde(skip)]
    pub is_edge: bool,
}

/// `portainer.EnvironmentEdgeSettings` (intervals in seconds).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase", default)]
pub struct EdgeSettings {
    pub async_mode: bool,
    pub ping_interval: i64,
    pub snapshot_interval: i64,
    pub command_interval: i64,
}

/// What users who are not administrators of the environment may do with containers
/// (`SecuritySettings`, camelCase as served). Everything is allowed by default, as in
/// the reference product; host management features are off.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct SecuritySettings {
    pub allow_bind_mounts_for_regular_users: bool,
    pub allow_privileged_mode_for_regular_users: bool,
    pub allow_volume_browser_for_regular_users: bool,
    pub allow_host_namespace_for_regular_users: bool,
    pub allow_device_mapping_for_regular_users: bool,
    pub allow_stack_management_for_regular_users: bool,
    pub allow_container_capabilities_for_regular_users: bool,
    pub allow_sysctl_setting_for_regular_users: bool,
    pub enable_host_management_features: bool,
}

impl Default for SecuritySettings {
    fn default() -> Self {
        Self {
            allow_bind_mounts_for_regular_users: true,
            allow_privileged_mode_for_regular_users: true,
            allow_volume_browser_for_regular_users: true,
            allow_host_namespace_for_regular_users: true,
            allow_device_mapping_for_regular_users: true,
            allow_stack_management_for_regular_users: true,
            allow_container_capabilities_for_regular_users: true,
            allow_sysctl_setting_for_regular_users: true,
            enable_host_management_features: false,
        }
    }
}

/// `PUT /api/endpoints/{id}/settings` (keys matched case-insensitively; absent fields
/// keep their value).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct EndpointSettingsUpdate {
    pub allowbindmountsforregularusers: Option<bool>,
    pub allowprivilegedmodeforregularusers: Option<bool>,
    pub allowvolumebrowserforregularusers: Option<bool>,
    pub allowhostnamespaceforregularusers: Option<bool>,
    pub allowdevicemappingforregularusers: Option<bool>,
    pub allowstackmanagementforregularusers: Option<bool>,
    pub allowcontainercapabilitiesforregularusers: Option<bool>,
    pub allowsysctlsettingforregularusers: Option<bool>,
    pub enablehostmanagementfeatures: Option<bool>,
    pub enablegpumanagement: Option<bool>,
    pub gpus: Option<Vec<serde_json::Value>>,
}

impl EndpointSettingsUpdate {
    pub fn apply(&self, s: &mut SecuritySettings) {
        let set = |dst: &mut bool, v: Option<bool>| {
            if let Some(v) = v {
                *dst = v;
            }
        };
        set(&mut s.allow_bind_mounts_for_regular_users, self.allowbindmountsforregularusers);
        set(&mut s.allow_privileged_mode_for_regular_users, self.allowprivilegedmodeforregularusers);
        set(&mut s.allow_volume_browser_for_regular_users, self.allowvolumebrowserforregularusers);
        set(&mut s.allow_host_namespace_for_regular_users, self.allowhostnamespaceforregularusers);
        set(&mut s.allow_device_mapping_for_regular_users, self.allowdevicemappingforregularusers);
        set(&mut s.allow_stack_management_for_regular_users, self.allowstackmanagementforregularusers);
        set(&mut s.allow_container_capabilities_for_regular_users, self.allowcontainercapabilitiesforregularusers);
        set(&mut s.allow_sysctl_setting_for_regular_users, self.allowsysctlsettingforregularusers);
        set(&mut s.enable_host_management_features, self.enablehostmanagementfeatures);
    }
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
            security_settings: SecuritySettings::default(),
            enable_gpu_management: false,
            gpus: vec![],
            edge: EdgeFields::default(),
        };
        let v = serde_json::to_value(&e).unwrap();
        for k in ["EdgeID", "EdgeKey", "EdgeCheckinInterval", "LastCheckInDate", "Heartbeat"] {
            assert!(v.get(k).is_some(), "missing {k}");
        }
        for k in ["Id", "Name", "Type", "URL", "PublicURL", "GroupId", "TagIds", "Status", "UserAccessPolicies"] {
            assert!(v.get(k).is_some(), "missing {k}");
        }
    }
}
