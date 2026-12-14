//! `/api/registries` payloads.

use serde::{Deserialize, Serialize};

/// Registry type codes of the compatible API.
pub mod registry_type {
    pub const QUAY: i64 = 1;
    pub const AZURE: i64 = 2;
    pub const CUSTOM: i64 = 3;
    pub const GITLAB: i64 = 4;
    pub const PROGET: i64 = 5;
    pub const DOCKER_HUB: i64 = 6;
    pub const ECR: i64 = 7;
    pub const GITHUB: i64 = 8;
}

/// Registry read model (the password is never returned).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct Registry {
    pub id: i64,
    #[serde(rename = "Type")]
    pub kind: i64,
    pub name: String,
    #[serde(rename = "URL")]
    pub url: String,
    #[serde(rename = "BaseURL")]
    pub base_url: String,
    pub authentication: bool,
    pub username: String,
    /// `{"<environment id>": {UserAccessPolicies, TeamAccessPolicies, Namespaces}}`
    /// (administrators only).
    pub registry_accesses: serde_json::Map<String, serde_json::Value>,
}

/// `POST /api/registries` and `PUT /api/registries/{id}` body (case-insensitive; on
/// update, absent fields keep their value and an empty password keeps the stored one).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct RegistryPayload {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, rename = "type")]
    pub kind: Option<i64>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub baseurl: Option<String>,
    #[serde(default)]
    pub authentication: Option<bool>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn read_model_shape() {
        let r = Registry {
            id: 1,
            kind: 3,
            name: "r".into(),
            url: "r.example".into(),
            base_url: String::new(),
            authentication: true,
            username: "u".into(),
            registry_accesses: Default::default(),
        };
        assert_eq!(
            serde_json::to_value(&r).unwrap(),
            json!({"Id": 1, "Type": 3, "Name": "r", "URL": "r.example", "BaseURL": "", "Authentication": true, "Username": "u", "RegistryAccesses": {}})
        );
    }

    #[test]
    fn payload_is_case_insensitive() {
        let p: RegistryPayload =
            crate::input::parse(br#"{"Name":"r","Type":8,"URL":"ghcr.io","Authentication":true,"Password":"x"}"#)
                .unwrap();
        assert_eq!((p.kind, p.url.as_deref(), p.password.as_deref()), (Some(8), Some("ghcr.io"), Some("x")));
    }
}
