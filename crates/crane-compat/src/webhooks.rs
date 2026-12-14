//! Service webhooks (`/api/webhooks`).

use serde::{Deserialize, Serialize};

/// `WebhookType`: 1 is a Swarm service (the only kind of the reference CE edition).
pub const SERVICE: i64 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct Webhook {
    pub id: i64,
    pub token: String,
    #[serde(rename = "ResourceId")]
    pub resource_id: String,
    #[serde(rename = "EndpointId")]
    pub endpoint_id: i64,
    #[serde(rename = "RegistryId")]
    pub registry_id: i64,
    #[serde(rename = "Type")]
    pub kind: i64,
}

/// `POST /api/webhooks` (keys matched case-insensitively).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct WebhookCreate {
    pub resourceid: String,
    pub endpointid: i64,
    #[serde(default)]
    pub registryid: i64,
    #[serde(default = "service")]
    pub webhooktype: i64,
}

fn service() -> i64 {
    SERVICE
}

/// `PUT /api/webhooks/{id}`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct WebhookUpdate {
    #[serde(default)]
    pub registryid: i64,
}

/// `GET /api/webhooks?filters={"ResourceID":..,"EndpointID":..}`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct WebhookFilters {
    #[serde(default)]
    pub resourceid: Option<String>,
    #[serde(default)]
    pub endpointid: Option<i64>,
}
