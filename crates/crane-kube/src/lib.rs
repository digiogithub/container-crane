//! Kubernetes adapter (kube-rs).
//!
//! - [`cluster`]: builds clients for in-cluster and kubeconfig environments.
//! - [`proxy`]: the raw API proxy behind `/api/endpoints/{id}/kubernetes/*`.
//! - [`permissions`]: which RBAC permission a Kubernetes API call needs.

pub mod apply;
pub mod cluster;
pub mod exec;
pub mod helm;
pub mod nodes;
pub mod permissions;
pub mod proxy;
pub mod scope;
pub mod shell;
