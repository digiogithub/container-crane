//! container-crane server library: configuration, state and HTTP router.
//!
//! The binary (`src/main.rs`) only wires these together.

pub mod api;
pub mod backup;
pub mod backup_s3;
pub mod client_ip;
pub mod config;
pub mod cron;
pub mod ecr;
pub mod git;
pub mod helm;
pub mod import;
pub mod jobs;
pub mod mcp;
pub mod notify;
pub mod project_watch;
pub mod relay;
pub mod s3;
pub mod sigv4;
pub mod state;
pub mod tls;
pub mod tunnel;
pub mod ui;
