# Project brief — container-crane

Owner: José F. Rives (via Pips, 2026-12-14). This is the founding brief of the project.

## Goal

Build **container-crane**: an MIT-licensed, Rust-based container management platform with
functionality equivalent to Portainer (https://github.com/portainer/portainer), but with a
clearly better UI/UX, and **compatible enough to replace an existing Portainer installation**
with ours.

## Requirements

1. **Feature parity with Portainer** (CE as baseline; note which BE features are worth having).
   Analyse Portainer's features end to end: Docker standalone, Docker Swarm, **Kubernetes**
   (pay special attention here: namespaces, applications/deployments, services, ingresses,
   config maps/secrets, volumes/PVCs, Helm charts, nodes, RBAC, kubectl shell, manifests/
   GitOps stacks), environments/endpoints, agent and edge agent, stacks (compose + git),
   templates, registries, users/teams/roles, access control, audit/activity logs, settings.
2. **Backend services in Rust** (single binary preferred; choose async stack, e.g. axum +
   tokio, bollard for Docker, kube-rs for Kubernetes; justify choices).
3. **Frontend**: research and pick a better web framework than Portainer's (Angular/React mix).
   Evaluate at least: Leptos, Dioxus (Rust/WASM end to end) vs SolidJS/SvelteKit + Rust WASM
   modules. Requirements:
   - **Web Workers + WASM** for heavy client-side work (log filtering/search over large streams,
     metrics aggregation, diffing manifests, YAML validation, etc.).
   - **Installable as a web app (PWA)**: manifest, service worker, offline shell.
   - Noticeably better interfaces: fast tables with virtualisation, keyboard navigation,
     command palette, live updates (WebSocket/SSE), dark/light themes.
4. **Terminal emulator** for container exec / kubectl shell / logs, the same family we integrated
   in Pando: Pando's web UI uses **xterm.js** (`/www/MCP/Pando/pando/web-ui/src/components/terminal/`)
   and its native desktop uses **libghostty-vt**. Evaluate **ghostty-web** (libghostty compiled to
   WASM, xterm.js-compatible API) as first choice, xterm.js as fallback. Read Pando's code for
   reference; do NOT edit the Pando repository.
5. **Drop-in replacement for Portainer**:
   - Compatible REST API for the endpoints that matter to existing tooling (Portainer API clients,
     Terraform provider, scripts). Document coverage.
   - Migration/import from an existing Portainer data store (`portainer.db`, BoltDB) and/or its
     API: environments, users, teams, stacks, registries, settings.
   - Evaluate compatibility with the Portainer Agent / Edge Agent protocol (reuse their agents
     vs ship our own) and recommend.
   - Same default ports/paths where sensible so a swap is easy.
6. **Helm installer for k3s**: a Helm chart (`charts/container-crane`) that installs it on k3s
   (Traefik ingress by default, local-path storage, ServiceAccount + RBAC, optional agent
   DaemonSet). Also a Docker/compose install for standalone hosts.
7. **Users and permissions**: local users, teams, roles, per-environment/per-resource RBAC.
   **SSO login with GitHub and Google Workspace (OIDC/OAuth2)**, allowed **only if the email
   was pre-authorised** by an admin (allow-list per email; optionally per domain/org as a
   separate, explicit setting). Unknown emails are rejected, never auto-provisioned.
8. **License: MIT.** Portainer CE is zlib-licensed: clean-room re-implementation. You may study
   its behaviour, API and docs; do not copy its source code or assets, and do not use its name
   or branding in the product.

## How to work

- Start with `git init` is done (empty repo). Create `README.md` (humans) and `AGENTS.md`
  (agents: layout, commands, conventions, what not to touch). Keep both current.
- All repository content in English (docs, comments, commits). Talk to José in Spanish.
- Phase 1 (do first, write under `docs/`):
  - `docs/portainer-feature-analysis.md` — full feature inventory, Kubernetes in depth, and
    the API surface needed for replacement.
  - `docs/architecture.md` + ADRs in `docs/adr/` — backend stack, frontend framework choice
    (with comparison), WASM/worker strategy, terminal choice, auth/SSO design, data store,
    agent strategy, Portainer compatibility and migration strategy.
  - `docs/roadmap.md` — milestones (MVP = Docker + Kubernetes core + auth/SSO + Helm chart).
- Phase 2: scaffold the workspace (Cargo workspace, frontend, chart) and build the MVP
  incrementally with tests. Use the `rust-fast-builds` skill conventions if useful.
- Advance autonomously; for reversible choices decide, record the decision in an ADR, continue.
- When Phase 1 is complete, send Pips a summary (`agentd send claude@pips-trabajo "..."`) with
  the key decisions and any open questions (Q1..Qn, each with options and your recommendation),
  then continue with Phase 2 without waiting unless a question is blocking.
- Report progress with `agentd task set/start/done/block` as in your global instructions.

## First steps (added by José, 2026-12-14) — do these before Phase 1 analysis

1. **README.md** (humans) and **AGENTS.md** (agents) with the initial content **and the
   scaffolding** of the repository: planned layout (Cargo workspace crates, frontend app,
   `charts/container-crane`, `docs/`, `docs/adr/`), build/test/run commands (placeholders
   marked TODO until they exist), conventions, what not to touch. Create the matching
   skeleton directories/files so the layout is real, then commit.
2. **gintrack project in this repo** to manage epics, stories and tasks:
   `gintrack init` in `/www/container-crane` (see `gintrack init --help`), then
   `gintrack add /www/container-crane` and `gintrack agent` to set up the Pando agent
   interface if it applies. Pando tools are connected in this repo (`.pando/`). Load the
   roadmap as epics/stories/tasks in gintrack as soon as Phase 1 defines it (one epic per
   major area: Docker, Swarm, Kubernetes, Auth/SSO+RBAC, UI/PWA/WASM, Terminal, Portainer
   compatibility + migration, Helm/k3s installer, Agent). Keep item states current as you work.
   Document the gintrack workflow in AGENTS.md.

## Do NOT

- Do not push to any remote or create GitHub repositories (ask first).
- Do not deploy to or touch any real cluster or server (no dkh, no client clusters). For testing
  use local throwaway environments only (k3d/kind/k3s in containers, local Docker).
- Do not edit other repositories (Pando, etc.): read only.
- Do not copy Portainer source code or assets.
- Commit locally on `main` freely with clear messages.
