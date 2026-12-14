//! Portainer-compatible REST API layer: DTOs, enums and conversions.
//!
//! Everything serialised under the compatible `/api/*` namespace is defined here
//! (PascalCase JSON, numeric enums). HTTP handlers live in `crane-server` and convert
//! between these DTOs and `crane-core` domain types. Request bodies are parsed
//! case-insensitively through [`input::parse`]. See ADR 0008.

pub mod edge;
pub mod endpoints;
pub mod gitops;
pub mod groups;
pub mod input;
pub mod kubernetes;
pub mod ownership;
pub mod registries;
pub mod stacks;
pub mod system;
pub mod teams;
pub mod templates;
pub mod users;
pub mod webhooks;
