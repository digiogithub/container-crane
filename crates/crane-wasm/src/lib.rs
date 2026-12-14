//! Rust code compiled to WebAssembly for the web UI workers (log filtering, YAML validation, diffs, metrics).
//!
//! The pure logic lives in [`logs`], [`manifest`], [`stream`] and [`yaml`] and is unit-tested natively
//! (`cargo test -p crane-wasm`). [`bindings`] is the thin `wasm-bindgen` layer the
//! web workers load (ADR 0004).

pub mod ansi;
pub mod bindings;
pub mod logs;
pub mod manifest;
pub mod stream;
pub mod yaml;
