//! container-crane server library: configuration, state and HTTP router.
//!
//! The binary (`src/main.rs`) only wires these together.

pub mod api;
pub mod backup;
pub mod client_ip;
pub mod config;
pub mod git;
pub mod helm;
pub mod import;
pub mod jobs;
pub mod mcp;
pub mod relay;
pub mod state;
pub mod tls;
pub mod ui;
