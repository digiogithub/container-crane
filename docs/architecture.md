# Architecture

This document gives the big picture; each decision is argued in an ADR under
`docs/adr/` (index in `docs/adr/README.md`). Feature scope and the compatible API surface
are in `docs/portainer-feature-analysis.md`; sequencing is in `docs/roadmap.md`.

## 1. System overview

```mermaid
flowchart LR
  subgraph Browser["Browser (PWA)"]
    UI[SvelteKit SPA]
    W[Web Workers<br/>crane-wasm]
    T[Terminal adapter<br/>xterm.js / ghostty-web]
    UI <--> W
    UI --- T
  end
  subgraph Server["container-crane (single Rust binary)"]
    R[axum router<br/>/api compat · /api/crane native · /ws · static UI]
    A[crane-auth<br/>JWT · API keys · OAuth/OIDC]
    P[crane-core RBAC]
    D[crane-docker<br/>bollard + raw proxy]
    K[crane-kube<br/>kube-rs + SSA + exec]
    S[(crane-store<br/>SQLite /data/crane.db)]
    J[jobs: snapshots,<br/>git polling, cleanup]
    X[subprocesses:<br/>docker compose · helm]
    M[crane-migrate<br/>portainer.db importer]
  end
  Tools[Terraform provider · CI actions · scripts] -->|/api, X-API-Key| R
  UI -->|HTTPS + SSE + WS| R
  R --> A --> P
  R --> D & K
  D -->|unix socket / TCP-TLS| DE[Docker Engine / Swarm]
  D -->|9001 signed| PA[Existing agents]
  K --> KC[Kubernetes API<br/>in-cluster / kubeconfig]
  R --> S
  J --> S
  X --> DE & KC
  M --> S
  IdP[GitHub / Google] <-->|OAuth2 / OIDC| A
```

## 2. Components

| Crate | Responsibility | Key deps |
|-------|----------------|----------|
| `crane-server` | binary, CLI/config, router assembly, websockets, SSE, embedded UI, jobs scheduler | axum, tokio, clap, memory-serve |
| `crane-core` | domain types (Environment, Stack, User, Team, Role, RoleBinding, ResourceControl, Registry), permission catalogue, pure `authorize()` | serde, thiserror |
| `crane-store` | SQLite schema + migrations, repository traits/impls, secret encryption | sqlx (sqlite), chacha20poly1305 |
| `crane-auth` | password hashing, JWT, API keys, OAuth2/OIDC flows, allow-list check, rate limiting | argon2, jsonwebtoken, oauth2, openidconnect |
| `crane-docker` | Docker/Swarm operations, raw Docker API proxy, agent connector, compose runner | bollard, hyper |
| `crane-kube` | Kubernetes resources, discovery, SSA manifest apply, exec/attach/logs, per-user SA, Helm runner, API proxy | kube, k8s-openapi |
| `crane-compat` | Portainer-compatible routes and DTOs (PascalCase, numeric enums), conversions | serde |
| `crane-migrate` | read-only bbolt reader, AES-GCM decrypt for `.edb`, source models, import mapping + report | aes-gcm |
| `crane-wasm` | logs filter, YAML validation, diffs, metrics downsampling (browser workers) | wasm-bindgen, regex, similar |

## 3. Request path

1. TLS termination (rustls) or plain HTTP (9000) behind a proxy.
2. Authentication middleware: cookie JWT (UI, with CSRF header on mutations) →
   `Authorization: Bearer` → `X-API-Key`. Produces a `Principal` (user, global role, teams).
3. Route handler resolves the target environment and calls
   `crane_core::rbac::authorize(principal, action, resource)`.
4. Adapter call (bollard/kube) or proxy passthrough; list responses are filtered per item
   for users limited by ownership/namespace access.
5. Mutations append an activity-log entry (async, batched).

Streams: logs and events via SSE (`text/event-stream`) for lists/tails; terminals via
websocket (binary frames + JSON resize control). Backpressure: bounded channels; slow
clients are dropped with a reason frame.

## 4. Environments and connectivity

| Type | Connection | Milestone |
|------|------------|-----------|
| Local Docker | unix socket `/var/run/docker.sock` | M1 |
| Remote Docker | TCP + TLS client certs | M1 |
| Kubernetes local | in-cluster ServiceAccount | M1 |
| Kubernetes kubeconfig | imported kubeconfig (stored encrypted) | M1 |
| Existing standard agent | HTTPS 9001, signed headers (ADR 0010) | M2 |
| Edge agent | polling + chisel tunnel on 8000 (ADR 0010) | M4 |

A periodic snapshot job (default 5 min, configurable per environment) records status,
counts and versions for the dashboard; live views query the environment directly.

## 5. Data

SQLite `/data/crane.db` (ADR 0002). Main tables: `users`, `teams`, `team_members`,
`sso_identities`, `sso_domain_rules`, `api_keys`, `roles`, `role_bindings`,
`environments`, `environment_groups`, `tags`, `registries`, `stacks`, `stack_git`,
`resource_controls`, `templates`, `settings` (key/JSON), `activity_log`, `auth_log`,
`secrets` (encrypted blobs referenced by id). Stack files under `/data/compose/{id}/`,
git checkouts under `/data/git/{id}/`, TLS under `/data/certs/`.

## 6. Security

- Secrets encrypted at rest (XChaCha20-Poly1305, key file 0600).
- SSO only for allow-listed, verified emails; provider subject pinned after first login
  (ADR 0006). No auto-provisioning.
- Per-user Kubernetes ServiceAccounts for shell/kubeconfig so the cluster enforces the
  same limits as our API (ADR 0007).
- Subprocesses run with a clean env and generated short-lived credentials.
- Security headers (CSP without `unsafe-eval` except `wasm-unsafe-eval`, HSTS on HTTPS,
  frame-ancestors none), rate-limited login, audit of all mutations.

## 7. Frontend

SvelteKit SPA (ADR 0003), embedded in the binary. Structure (planned, `web/src`):
`routes/` (environments, docker, swarm, kubernetes, stacks, settings, users),
`lib/api/` (generated client), `lib/components/` (DataTable with virtualisation,
CommandPalette, ResourceDetail, YamlEditor, LogViewer), `lib/terminal/` (adapter, ADR
0005), `lib/workers/` (comlink wrappers around `crane-wasm`, ADR 0004), `lib/stores/`
(session, theme, live subscriptions). PWA: app shell precache, update prompt,
offline page; API data is never cached by the service worker.

UX principles over the reference UI: every list virtualised and filterable client-side;
everything reachable from the command palette; keyboard shortcuts (`g c` containers,
`/` filter, `?` help); live state without manual refresh; YAML/form dual editing for
Kubernetes objects; logs viewer handling millions of lines; consistent detail pages
with tabs (overview, YAML, events, logs, terminal).

## 8. Compatibility and migration

- `/api/*` compatible layer (ADR 0008) with tiered coverage tracked in
  `docs/api-coverage.md`; same ports and `/data` layout.
- Importer for `portainer.db`/`.edb` and API-based import (ADR 0009).
- Existing standard agents reused (ADR 0010).

## 9. Deployment

Container image with the binary + `docker` CLI/compose plugin + `helm` (ADR 0011, 0012);
Helm chart for k3s (Traefik ingress, local-path PVC, SA + RBAC, optional agent
DaemonSet); compose file for standalone Docker.

## 10. Testing strategy

- Unit: pure crates (`crane-core` RBAC tables, DTO round-trips, bbolt reader on
  generated fixtures, WASM functions natively).
- Integration: store against in-memory SQLite; HTTP handlers through `tower::ServiceExt`
  with fake adapters.
- Environment tests (`#[ignore]`, run explicitly): local Docker daemon, k3d cluster,
  pinned agent images. Never real clusters.
- UI: Vitest for logic, Playwright e2e against a local server.

## 11. Open questions (decisions taken provisionally; see the Phase 1 summary)

1. SSO domain/org rule behaviour when no allow-list entry matches: decided 2026-12-14 on
   the recommendation (a pending request; the account is created only on an
   administrator's approval, with no environment access), see ADR 0006.
2. Terminal default engine: xterm.js now, ghostty-web behind a flag (recommended) vs.
   ghostty-web default now.
3. Name/brand in UI and image (`container-crane`, `ghcr.io/<org>/container-crane`?) and
   where the repo will be published (affects chart/image references).
4. Whether migration (M2) should move into the MVP (M1) for an early real swap test.
5. Running the reference product's public image in local Docker (throwaway) to generate
   import fixtures and verify the encryption/agent details marked unverified in the
   feature analysis (recommended; no data leaves the machine).
6. Edge tunnel in M4 via the upstream chisel binary as a managed sidecar (MIT) before a
   native implementation (recommended).
