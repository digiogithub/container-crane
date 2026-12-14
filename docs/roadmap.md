# Roadmap

Milestones are tracked in gintrack (project `CRANE`, see AGENTS.md); each milestone
below is a gintrack milestone and each bullet group maps to stories under the epic named
in brackets. Dates are not committed; order is.

Epics: **[PLAT]** Platform/core · **[DOCKER]** Docker standalone · **[SWARM]** Docker
Swarm · **[K8S]** Kubernetes · **[AUTH]** Auth/SSO + RBAC · **[UI]** UI/PWA/WASM ·
**[TERM]** Terminal · **[COMPAT]** Portainer compatibility + migration · **[HELM]**
Helm/k3s installer and compose · **[AGENT]** Agent / Edge.

## M0 — Foundations

Goal: a running server skeleton with persistence, config and the UI shell, so features
can land incrementally with tests.

- [PLAT] Workspace, toolchain, lint/test gates; server skeleton (axum, config/CLI flags,
  tracing, graceful shutdown, `/api/status`, `/api/system/version`); SQLite store with
  migrations; secret encryption; background task scheduler.
- [UI] Web app scaffold (SvelteKit SPA + Svelte 5 + TypeScript, ADR 0003), routing, layout, theme
  (dark/light), API client generated from Rust types, embed in the binary; PWA manifest
  + service worker (offline shell).
- [UI] WASM crate + worker plumbing with one real function (log filter) end to end.
- [HELM] Dockerfile (multi-stage) and compose file running the skeleton.

## M1 — MVP: Docker + Kubernetes core + auth/SSO + Helm chart

Goal: usable day-to-day for a single team on Docker hosts and k3s.

- [AUTH] Local users (argon2id), first-run admin setup, JWT sessions (cookie + bearer),
  API keys, logout/revocation; GitHub and Google SSO with email allow-list (no
  auto-provisioning); teams; global admin/user; per-environment role bindings with the
  built-in roles; activity log of mutations.
- [PLAT] Environments: local Docker socket, remote Docker API (TCP/TLS), Kubernetes
  local (in-cluster) and kubeconfig import; groups and tags; periodic snapshots and
  health.
- [DOCKER] Dashboard; containers (list/inspect/create/start/stop/restart/kill/remove/
  rename, logs streaming, stats); images (list/pull/remove/inspect, prune); networks;
  volumes; events stream; compose stacks from editor/upload (via `docker compose`).
- [K8S] Namespaces (list/create/delete, quotas view); applications (Deployments,
  StatefulSets, DaemonSets, Pods: list/detail/scale/restart/delete, logs, events);
  services; ingresses; ConfigMaps and Secrets; PVCs/volumes; nodes (list/detail,
  cordon/uncordon/drain); manifest apply (server-side apply) as stacks; namespace access
  per user/team.
- [TERM] Web terminal: container exec/attach and pod exec over websockets; log viewer
  with worker-side filtering and search.
- [UI] Virtualised tables with sort/filter, command palette, keyboard navigation, live
  updates (SSE/websocket), YAML editor with worker-side validation.
- [COMPAT] Tier-1 basics needed by the UI-independent tools from day one: `POST
  /api/auth`, `X-API-Key`, `/api/status`, `/api/endpoints` (list/get), Docker and
  Kubernetes proxies under `/api/endpoints/{id}/…`.
- [HELM] Helm chart for k3s (Traefik ingress, local-path PVC, ServiceAccount + RBAC),
  install test on k3d; compose install for standalone hosts; docs.

## M2 — Drop-in replacement

Goal: replace an existing installation in place and keep its tooling working.

- [COMPAT] Full tier-1 API (endpoints CRUD incl. form-data creation, groups, tags,
  stacks create/update/redeploy/start/stop/delete/webhooks, registries, users, teams,
  memberships, settings, API keys, websocket exec/attach); API coverage table and
  contract tests; Terraform provider smoke suite against a local instance.
- [COMPAT] `portainer.db` importer (BoltDB reader, mapping, ids preserved, encrypted
  store support, report), auto-import on first start; API-based import.
- [AGENT] Support for existing Portainer Agents (standard mode) as environment type.
- [DOCKER] Git-backed stacks with polling and webhooks; registries (credentials, use on
  pull/deploy); image build from Dockerfile/upload; container create form parity.
- [K8S] Kubeconfig download per user; per-user ServiceAccount for the web kubectl shell;
  web kubectl shell.

## M3 — Swarm, Kubernetes advanced, templates

- [SWARM] Cluster/nodes, services (create/update/scale/rollback, tasks, logs), configs,
  secrets, Swarm stacks.
- [K8S] Helm (repositories, install/upgrade/rollback/uninstall, values editor); GitOps
  stacks from git with auto-update; application create/edit forms; cluster settings
  (ingress classes, storage classes, over-commit); metrics (metrics-server) charts.
- [UI] App templates (compatible JSON format) and custom templates; manifest diff viewer
  (worker); metrics aggregation (worker).
- [COMPAT] Tier-2 API (resource controls, templates, Helm endpoints, backup/restore).
- [AUTH] Resource ownership (resource controls) UI; LDAP; generic OIDC provider;
  domain/org SSO rules (explicit setting).

## M4 — Edge and extended

- [AGENT] Edge Agent support (tunnel on 8000, polling, async mode) — reuse vs own agent
  per ADR 0010; our own `crane-agent` if the ADR's conditions are met.
- [PLAT] Backups (local + S3), restore; notifications; audit log UI with export;
  registry browsing. Image vulnerability info (Trivy integration) is out of M4 (decided
  2026-12-14); it may come back as an optional integration later.
- [HELM] Agent DaemonSet option in the chart; multi-cluster agent install docs.

## Definition of done (every story)

Tests (unit + integration where an adapter is involved, `#[ignore]` for ones needing
Docker/k3d), docs updated (README/AGENTS/ADR/API coverage), gintrack item moved to
`done`, commit referencing the item id.
