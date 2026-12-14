//! Portainer-compatible REST API layer: DTOs, enums and conversions.
//!
//! Everything serialised under the compatible `/api/*` namespace is defined here
//! (PascalCase JSON, numeric enums). HTTP handlers live in `crane-server` and convert
//! between these DTOs and `crane-core` domain types. See ADR 0008.

pub mod system;
