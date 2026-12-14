# 0001 — Backend stack: Rust, tokio, axum, single binary

Status: Accepted (2026-12-14)

## Context

The brief requires Rust backend services, preferably a single binary, that manage
Docker standalone, Swarm and Kubernetes, proxy the Docker and Kubernetes APIs
(Portainer tooling relies on `/api/endpoints/{id}/docker/*` and `/kubernetes/*`),
stream logs/exec/attach over websockets, and serve the web UI.

## Decision

- **Runtime**: `tokio` (multi-thread). It is the de-facto async runtime; every
  library we need (bollard, kube, hyper, sqlx) is built on it.
- **HTTP**: `axum` + `tower` / `tower-http` (compression, CORS off by default, tracing,
  timeouts, request ids). axum's extractors and router nest cleanly, it supports
  websockets natively, and `hyper` underneath lets us write raw reverse proxies
  (Docker/Kubernetes API passthrough with streaming bodies and connection upgrades
  for `exec`/`attach`).
- **TLS**: `rustls` (via `axum-server`/`tokio-rustls`); self-signed certificate
  generated with `rcgen` on first start, like the reference product does on 9443.
- **Docker**: `bollard` (typed API, unix socket / TCP / TLS, streaming). The raw
  proxy uses hyper directly over the same connector so unknown endpoints pass through.
- **Kubernetes**: `kube` + `k8s-openapi` (typed resources, watchers, exec/attach,
  in-cluster and kubeconfig auth). Dynamic objects (`DynamicObject`, discovery) for
  CRDs and generic manifest apply (server-side apply).
- **Persistence**: see ADR 0002.
- **Serialization/API docs**: `serde`; `utoipa` for an OpenAPI document of our native
  API (`/api/v2` is not planned; the native API lives under `/api/crane/*`, see 0008).
- **Observability**: `tracing` + `tracing-subscriber` (JSON or pretty), Prometheus
  metrics at `/metrics` (opt-in).
- **Errors**: `thiserror` in library crates, `anyhow` in the binary.
- **CLI/config**: `clap` (derive) with env-var fallbacks; flags mirror the reference
  product where it eases migration (`--data`, `--bind`, `--bind-https`, `--tunnel-port`,
  `--admin-password-file`, `--http-disabled`, `--ssl*`).
- **Single binary**: the web UI is built ahead of time and embedded (`rust-embed` with
  pre-compressed assets); the WASM worker modules ship inside the UI bundle.
- **Crate split** (see AGENTS.md): domain (`crane-core`) free of I/O so policy logic is
  unit-testable; adapters per backend; compatibility layer isolated in `crane-compat`.

## Alternatives

- actix-web: fast and mature, but its own runtime model complicates sharing hyper
  connectors for proxying; axum fits tower middleware we need anyway.
- Shelling out to `docker`/`kubectl`: simpler at first, but no streaming control, poor
  error typing, and a hard runtime dependency. Rejected except for compose and Helm
  (ADR 0012).
- Multiple services (API, worker, proxy): unnecessary operational weight for the target
  audience; a single process with background tasks suffices.

## Consequences

- One static-ish binary (glibc or musl) plus the embedded UI; container image is tiny.
- Background work (snapshots, git polling for stacks, metrics) runs as tokio tasks with a
  small internal scheduler; horizontal scaling is not a goal for v1 (same as the
  reference product).
- Dev build speed matters: workspace uses the fast-build profiles from Cargo.toml.
