//! Domain model: environments, stacks, users, teams, roles, RBAC policy evaluation.
//!
//! This crate performs no I/O and has no async runtime dependency, so every rule in it
//! is unit-testable. Ids are plain integers so ids imported from an existing
//! installation can be preserved (ADR 0002).

pub mod model;
pub mod ownership;
pub mod rbac;
