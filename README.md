# container-crane

An open-source (MIT) container management platform written in Rust, for Docker
standalone, Docker Swarm and Kubernetes. It aims at feature parity with the common
container-management UIs, a faster and friendlier interface, and enough API and
data compatibility to replace an existing Portainer installation in place.

> Status: early development. The MVP (milestone M1) is complete and most of M2
> (drop-in replacement) works; nothing here is production-ready yet.
> What works today:
> - Local users, teams, sessions and API keys; GitHub/Google/OIDC SSO with an allow-list;
>   LDAP sign-in with group-to-team mapping;
>   RBAC with per-environment roles and Kubernetes namespace access.
> - Environments: Docker socket/TCP/TLS, existing standard agents (Docker and
>   Kubernetes), Kubernetes in-cluster/kubeconfig; Docker and Kubernetes API proxies; per-user kubeconfig.
> - Container exec/attach and pod exec over websocket; compose and manifest stacks
>   from the editor or from git (webhooks, auto-update; file stacks get webhooks too); registries with pull
>   credentials and browsing (repositories, tags, manifests, tag deletion); node cordon/drain; snapshots; activity log.
> - Persistent notifications (environment down/up, failed stack deployments, auto-updates and
>   scheduled backups) under the bell, forwarded to Slack/Discord/Google Chat/generic webhooks.
> - Import of an existing `portainer.db`/`.edb` on first start; HTTPS on 9443.
> - Projects: a sidebar section per application (whole namespaces of a Kubernetes environment,
>   or picked workloads in them) with its workloads, pods, URLs and warnings, shown to the users
>   who can reach those namespaces. Project alerts (degraded workloads, failed cron jobs) go to
>   the global channels and to channels the project's team leaders set up themselves.
> - Web UI (PWA) for all of the above; each user can fold sidebar sections and hide entries (kept in the browser).
> - Kubernetes application form (Deployment/StatefulSet/DaemonSet with Service, Ingress,
>   env, volumes, resources, probes) and YAML editing, both validated with a server dry run
>   and previewed as a live-vs-new diff computed in a WebAssembly worker; cluster settings
>   (allowed ingress classes, default storage class).
> - Kubernetes workload pages: Deployments, StatefulSets (scale, rolling restart, pods),
>   CronJobs (suspend/resume, run now, last result) and Jobs (status, duration, owner,
>   pod logs, delete), limited to the namespaces each user can reach.
> - Web kubectl shell (per-user pod and ServiceAccount) and import from a running
>   instance through its API.
>
> - Docker Swarm: services, tasks, configs, secrets and Swarm stacks; Helm repositories and
>   releases (install, upgrade, rollback) in the UI.
>
> - Edge agents: environments behind NAT or firewalls; the existing edge agent polls the
>   server and opens a reverse tunnel only when needed (Docker verified with the real agent).
>
> Not yet: edge stacks, edge jobs, edge groups and automatic onboarding with a global key.
> See `docs/api-coverage.md` for the compatible API and `docs/roadmap.md`.

## Highlights (planned)

- Single Rust binary: REST API, websocket streams and the embedded web UI.
- Docker, Swarm and Kubernetes (namespaces, workloads, services, ingresses,
  config maps/secrets, PVCs, Helm, nodes, RBAC, web kubectl shell, GitOps stacks).
- Installable web app (PWA) with virtualised tables, command palette, keyboard
  navigation, live updates and dark/light themes. Heavy client work (log search,
  manifest diffs, YAML validation, metrics) runs in Web Workers backed by WebAssembly.
- Web terminal for container exec, logs and kubectl shell.
- Local users, teams, roles and per-environment RBAC. SSO with GitHub, Google
  Workspace and any OpenID Connect provider (Keycloak, Authentik, Entra ID, ...),
  restricted to email addresses an administrator pre-authorised; optional domain or
  GitHub organisation rules turn other sign-ins into requests an administrator approves.
  LDAP sign-in (ldap://, ldaps://, StartTLS; reader account; optional group search mapped
  to teams by name; optional user auto-creation), configured in Settings → Authentication;
  administrators with a local password keep signing in locally.
- Portainer-compatible API for the endpoints existing tooling uses, and an importer
  for an existing `portainer.db`.
- Helm chart for k3s and a compose file for standalone Docker hosts.
- Backup and restore of the whole instance (optionally password-encrypted): download
  an archive, or upload it on a schedule to any S3-compatible storage (AWS S3, MinIO,
  RustFS...) with retention, and restore from a bucket key (Settings → Backup).
- MCP server at `/mcp` so users connect their AI agents to read status and logs and
  manage workloads with their own rights.

## Repository layout

```
crates/
  crane-server/    binary `container-crane`: HTTP API, websockets, embedded UI
  crane-core/      domain model and RBAC policy
  crane-store/     embedded database and migrations
  crane-docker/    Docker Engine / Swarm adapter
  crane-kube/      Kubernetes adapter (resources, Helm, shell)
  crane-auth/      local auth, JWT, API keys, GitHub/Google/OpenID Connect SSO
  crane-compat/    Portainer-compatible REST API layer
  crane-migrate/   importer for portainer.db (BoltDB) and the Portainer API
  crane-wasm/      Rust compiled to WebAssembly for the UI workers
web/               web UI (PWA)
charts/container-crane/   Helm chart (k3s by default)
deploy/compose/    compose install for standalone Docker hosts
docs/              analysis, architecture, roadmap; docs/adr/ holds the ADRs
```

## Install

Releases publish a multi-arch image (linux/amd64, linux/arm64) and a Helm chart to
GHCR; see [Releases](https://github.com/digiogithub/container-crane/releases).

Docker (standalone host):

```sh
docker run -d --name container-crane --restart=always \
  --group-add "$(stat -c %g /var/run/docker.sock)" \
  -p 9443:9443 -p 8000:8000 \
  -v /var/run/docker.sock:/var/run/docker.sock -v crane_data:/data \
  ghcr.io/digiogithub/container-crane:latest
```

The image runs as a non-root user; `--group-add` gives it the Docker socket's group.

or `docker compose -f deploy/compose/compose.yaml up -d`. Kubernetes (k3s defaults:
Traefik ingress, local-path storage; see `charts/container-crane/values.yaml`):

```sh
helm install crane oci://ghcr.io/digiogithub/charts/container-crane \
  --namespace container-crane --create-namespace
```

Open `https://<host>:9443` and create the first administrator within five minutes, with
the setup token the server prints in its log (`docker logs container-crane`), or start
it with `--admin-password-file`.

## Requirements

- Rust stable (pinned by `rust-toolchain.toml`) with the `wasm32-unknown-unknown` target
- Node 24+ and pnpm (web UI), wasm-pack (WASM workers)
- Docker (local testing), optionally k3d/kind for Kubernetes testing

## Build and run

```sh
(cd web && pnpm install && pnpm build)   # web UI + WASM into web/build (embedded)
cargo build --release -p crane-server    # target/release/container-crane
echo 'a-long-admin-password' > /tmp/admin-pw
./target/release/container-crane --data ./data --admin-password-file /tmp/admin-pw
```

Defaults: HTTP on `:9000`, HTTPS on `:9443` (self-signed certificate under
`<data>/certs/` unless `--tls-cert`/`--tls-key` are given), data in `--data`.
Without `--admin-password-file`, the first administrator is created from the UI or
`POST /api/users/admin/init` with the setup token printed in the log (valid for 5
minutes). `container-crane --help` lists every flag; each has a `CRANE_*`
environment variable. SSO: `--github-client-id/--github-client-secret`,
`--google-client-id/--google-client-secret`, and for a generic OpenID Connect provider
`--oidc-issuer` (https; endpoints from its discovery document), `--oidc-client-id`,
`--oidc-client-secret`, `--oidc-name` (login button) and `--oidc-scopes`; all need
`--public-url`, and the redirect URI to register is
`<public-url>/api/auth/oauth/{github,google,oidc}/callback`. Behind a reverse proxy,
list its addresses in `--trusted-proxies` (default loopback only): `X-Forwarded-For`
from any other peer is ignored, so it cannot be spoofed to dodge the login rate limit.
Edge agents (environments behind NAT or firewalls) poll the API and open a reverse
tunnel to `--tunnel-addr` (default `0.0.0.0:8000`; `--tunnel-disabled` turns it off);
`--edge-checkin-interval` sets their poll interval and `--edge-tunnel-idle` closes a
tunnel unused for that many seconds (idle means no traffic, so a console left silent
longer than that loses its tunnel). Add an edge environment from the Environments page:
it shows the edge ID, the edge key and the `docker run` command for the agent. Expose the
tunnel port only to the networks your agents come from.

Replacing an existing installation: stop it, then start container-crane with
`--import-portainer <its data directory>` (plus `--import-key-file` for an encrypted
`portainer.edb`). Users keep their passwords and API keys; environments, groups, tags,
teams, access policies and compose/manifest stacks keep their ids. The import runs once
on an empty database and writes `<data>/import-report.json`. Ports stay the same
(9000/9443/8000).

Other installs:

- Docker image: `docker build -t container-crane:dev .`
- Compose on a Docker host: `deploy/compose/` (see its README).
- Kubernetes (k3s by default): `helm install crane charts/container-crane`
  (values documented in `charts/container-crane/values.yaml`).
- A remote cluster managed through the standard agent: install only the agent with
  `helm install crane-agent charts/container-crane -n crane-agent --create-namespace
  --set server.enabled=false --set agent.enabled=true --set agent.secretName=<secret>`
  (the secret's `agentSecret` key is also given to the server as `AGENT_SECRET`), then
  add `<node-ip>:30778` as an agent environment.
  `docs/agents.md` covers agents on several hosts and clusters.

Development: `cd web && pnpm dev` serves the UI with `/api` proxied to
`127.0.0.1:9000`. Checks run through Sluice gates (`fmt`, `clippy`, `test`,
`chart`, `web`); see `AGENTS.md`.

## Backups to S3

Settings → Backup → "Scheduled backups to S3" (administrators): endpoint (empty for AWS;
https, or http on loopback only), region, bucket, key prefix, access key, path-style
addressing, archive password, a cron schedule in UTC and how many archives to keep.
"Back up now" uploads immediately; the last run is shown there and in the activity
log. The API is `/api/backup/s3/{settings,execute,status,backups,restore}`
(`docs/api-coverage.md`, ADR 0013). To restore a fresh install from a bucket, send
`POST /api/backup/s3/restore` with the setup token and the connection details.

## Connecting an AI agent (MCP)

container-crane serves the Model Context Protocol at `https://<host>/mcp`
(Streamable HTTP). Create an API key in *My account → Access tokens*, then, for
example in Claude Code:

```sh
claude mcp add --transport http crane https://crane.example.com/mcp \
  --header "X-API-Key: <your key>"
```

The agent acts with your rights: it sees only the environments, namespaces and
resources you can see, and every change it makes is in the activity log, marked
`(mcp)`. Tools cover environments and their status, containers (list, inspect,
logs, stats, start/stop/restart, remove), Swarm services (list, logs, update,
scale), stacks (list, file, start/stop/redeploy) and Kubernetes (pods, logs,
workloads, events, Helm releases, scale, rolling restart, pod delete), plus the
notifications you can see (listing them does not mark them read).
Management tools (the ones that change something) are off for everyone until an
administrator grants them to a role (all administrators / all standard users), a team
or a single user; the user's own permissions still apply to every change.
`McpWriteTools` is a global upper limit and `McpEnabled` turns the endpoint off.
Design: `docs/adr/0014-mcp-server.md`.

## Documentation

- `docs/00-brief.md` — founding brief
- `docs/portainer-feature-analysis.md` — feature inventory and API surface
- `docs/architecture.md` and `docs/adr/` — architecture and decisions
- `docs/roadmap.md` — milestones
- `docs/agents.md` — agents on remote hosts and clusters

## License

MIT, see `LICENSE`. container-crane is an independent clean-room implementation and
is not affiliated with Portainer.
