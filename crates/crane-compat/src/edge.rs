//! Edge agent polling (`GET /api/endpoints/{id}/edge/status`), lowercase JSON as the
//! agent reads it.

use serde::{Deserialize, Serialize};

/// Tunnel state told to the agent in [`PollStatus::status`].
pub mod tunnel_status {
    /// No tunnel wanted: the agent closes an open one.
    pub const IDLE: &str = "IDLE";
    /// The server wants a tunnel: the agent opens one with the sealed credentials.
    pub const REQUIRED: &str = "REQUIRED";
    /// The tunnel is up.
    pub const ACTIVE: &str = "ACTIVE";
}

/// Answer to an edge agent's poll.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PollStatus {
    pub status: String,
    /// Port named in the agent's reverse remote (`R:<port>:<agent api>`).
    pub port: u16,
    /// Edge jobs (none here).
    pub schedules: Vec<serde_json::Value>,
    /// Seconds until the next poll.
    pub checkin: f64,
    /// Sealed `user:password` for the tunnel (empty unless `REQUIRED`).
    pub credentials: String,
    /// Edge stacks (none here).
    pub stacks: Vec<serde_json::Value>,
    pub edge_configurations: serde_json::Map<String, serde_json::Value>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serialises_with_the_agent_field_names() {
        let p = PollStatus {
            status: tunnel_status::REQUIRED.into(),
            port: 49152,
            schedules: vec![],
            checkin: 5.0,
            credentials: "x".into(),
            stacks: vec![],
            edge_configurations: Default::default(),
        };
        let v = serde_json::to_value(&p).unwrap();
        assert_eq!(v["status"], "REQUIRED");
        assert_eq!(v["port"], 49152);
        assert_eq!(v["checkin"], 5.0);
        assert_eq!(v["credentials"], "x");
        assert!(v["schedules"].as_array().unwrap().is_empty() && v["stacks"].as_array().unwrap().is_empty());
        assert!(v["edge_configurations"].is_object());
    }
}
