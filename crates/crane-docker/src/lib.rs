//! Docker Engine and Swarm adapter.
//!
//! - [`engine`]: connections to an engine (unix socket, TCP; TLS and agents later).
//! - [`proxy`]: the reverse proxy behind `/api/endpoints/{id}/docker/*`.
//! - [`permissions`]: which RBAC permission a Docker API call needs.
//!
//! The UI and compatible clients drive most Docker features through the proxy, exactly
//! like with the reference product, so this crate stays small; typed calls (bollard)
//! are added where the server itself needs them (ADR 0001).

pub mod agent;
pub mod compose;
pub mod edge;
pub mod engine;
pub mod permissions;
pub mod proxy;
pub mod registry;
