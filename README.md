# container-crane

An open-source (MIT) container management platform written in Rust, for Docker
standalone, Docker Swarm and Kubernetes. It aims at feature parity with the common
container-management UIs, a faster and friendlier interface, and enough API and
data compatibility to replace an existing Portainer installation in place.

> Status: early development (Phase 1: analysis and architecture; Phase 2: MVP).
> Nothing here is production-ready yet.

## Highlights (planned)

- Single Rust binary: REST API, websocket streams and the embedded web UI.
- Docker, Swarm and Kubernetes (namespaces, workloads, services, ingresses,
  config maps/secrets, PVCs, Helm, nodes, RBAC, web kubectl shell, GitOps stacks).
- Installable web app (PWA) with virtualised tables, command palette, keyboard
  navigation, live updates and dark/light themes. Heavy client work (log search,
  manifest diffs, YAML validation, metrics) runs in Web Workers backed by WebAssembly.
- Web terminal for container exec, logs and kubectl shell.
- Local users, teams, roles and per-environment RBAC. SSO with GitHub and Google
  Workspace, restricted to email addresses an administrator pre-authorised.
- Portainer-compatible API for the endpoints existing tooling uses, and an importer
  for an existing `portainer.db`.
- Helm chart for k3s and a compose file for standalone Docker hosts.

## Repository layout

```
crates/
  crane-server/    binary `container-crane`: HTTP API, websockets, embedded UI
  crane-core/      domain model and RBAC policy
  crane-store/     embedded database and migrations
  crane-docker/    Docker Engine / Swarm adapter
  crane-kube/      Kubernetes adapter (resources, Helm, shell)
  crane-auth/      local auth, JWT, API keys, GitHub/Google SSO
  crane-compat/    Portainer-compatible REST API layer
  crane-migrate/   importer for portainer.db (BoltDB) and the Portainer API
  crane-wasm/      Rust compiled to WebAssembly for the UI workers
web/               web UI (PWA)
charts/container-crane/   Helm chart (k3s by default)
deploy/compose/    compose install for standalone Docker hosts
docs/              analysis, architecture, roadmap; docs/adr/ holds the ADRs
```

## Requirements

- Rust stable (pinned by `rust-toolchain.toml`) with the `wasm32-unknown-unknown` target
- Node 22+ and pnpm (web UI) — TODO once the UI is scaffolded
- Docker (local testing), optionally k3d/kind for Kubernetes testing

## Build and run

```sh
cargo build --release            # builds target/release/container-crane
./target/release/container-crane # TODO: flags and defaults (ports 9000/9443, /data)
```

TODO: web UI build, Docker image, Helm install instructions.

## Documentation

- `docs/00-brief.md` — founding brief
- `docs/portainer-feature-analysis.md` — feature inventory and API surface
- `docs/architecture.md` and `docs/adr/` — architecture and decisions
- `docs/roadmap.md` — milestones

## License

MIT, see `LICENSE`. container-crane is an independent clean-room implementation and
is not affiliated with Portainer.
