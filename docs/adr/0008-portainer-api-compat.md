# 0008 — Portainer-compatible API layer

Status: Accepted (2026-12-14)

## Context

To replace an existing installation in place, the tools pointed at it must keep working:
the official Terraform provider, CI actions that deploy stacks, curl scripts, and the
agents. They use the REST API under `/api`, PascalCase JSON, integer ids, JWT or
`X-API-Key` authentication, and the Docker/Kubernetes passthrough proxies. The full
surface and its priorities are inventoried in `docs/portainer-feature-analysis.md`.

## Decision

- **One router, two faces**:
  - `/api/*` — the compatible API: DTOs and conversions in `crane-compat` (pure),
    handlers in `crane-server/src/api/`. DTOs
    (`#[serde(rename_all = "PascalCase")]` plus explicit renames such as `Id`, `URL`,
    `TLSConfig`) and the same numeric enums (endpoint types, stack types, roles,
    resource-control types). Handlers convert DTOs ⇄ `crane-core` domain types; no
    domain type is serialised directly in this namespace.
  - `/api/crane/*` — our native API, designed freely (snake_case, cursor pagination,
    SSE/websocket live updates), documented with OpenAPI. The web UI uses the native API
    plus the proxies.
- **Case-insensitive input**: the reference server decodes JSON case-insensitively and
  real clients depend on it (e.g. `stackFileContent`, `swarmID`). Compat DTOs accept any
  casing of field names on input (custom deserialiser: keys are matched
  case-insensitively against the DTO's fields) and always answer in the reference casing,
  including its documented exceptions (`jwt`, tag `ID`, create payloads with
  `GroupID`/`TagIDs` vs read models with `GroupId`/`TagIds`).
- **Stacks**: current create paths
  `/api/stacks/create/{standalone|swarm|kubernetes}/{string|file|repository|url}?endpointId=`
  plus an alias for the legacy `POST /api/stacks?type=&method=&endpointId=` (removed
  upstream in 2.27 but still called by older CI actions). Docker stack create/update/
  redeploy are asynchronous since 2.41 (response with `Status = 3` "deploying", 409 on a
  concurrent operation); we follow that.
- **Setup token**: fresh instances since 2.43 require `X-Setup-Token` for the initial
  admin creation; we implement the same first-run protection.
- **Proxies kept byte-compatible**: `/api/endpoints/{id}/docker/*` and
  `/api/endpoints/{id}/kubernetes/*` forward to the target engine/cluster (directly, via
  agent, or via tunnel) after RBAC checks, with list filtering for non-admin users and
  resource-control injection on create, mirroring observable behaviour.
- **Coverage tiers**, tracked in `docs/api-coverage.md` with a test per row:
  - Tier 1 (MVP): auth, status/version, users/me, API keys, endpoints CRUD, endpoint
    groups, tags, Docker proxy, Kubernetes proxy, stacks (create from string/file/git,
    update, redeploy from git, start/stop, delete, webhooks), registries, teams, team
    memberships, settings (read + the fields Terraform writes), websocket exec/attach.
  - Tier 2 (M3): resource controls, custom templates, app templates, Helm endpoints,
    Kubernetes helper endpoints used by scripts, backup/restore, edge groups/stacks.
  - Tier 3: everything else; unknown `/api/*` routes return 404 with a JSON body
    stating the endpoint is not implemented (logged, counted in metrics).
- **Contract tests**: golden JSON fixtures we write from the public API documentation
  (not copied from the reference source) and round-trip tests per DTO; an optional
  integration suite runs the Terraform provider against a local instance. Amended
  2026-12-14 (José): the suite runs with **OpenTofu**, not Terraform
  (`scripts/tofu-smoke.sh`, provider `portainer/portainer` 3.1 from the OpenTofu
  registry): apply, a plan that must be empty (no drift), destroy; core resources
  (tags, groups, teams, users, memberships, registries, custom templates, GitOps
  sources, data sources) without Docker, plus a local Docker environment with a volume,
  a network and a compose stack when `SMOKE_DOCKER=1`. It found two compatibility
  bugs on its first run: `null` for empty lists (Go clients send it; the compatible
  input parser now treats `null` as absent) and `Hash` of `/api/motd` (a Go byte
  slice, so a base64 string, although the spec says array). TLS flags sent for
  `unix://` Docker environments are ignored, as the reference does.
- **Versioning**: `/api/system/version` reports a compatibility version string (the
  reference version we target) next to our own version, because some clients branch on
  it. The value is configurable.
- **Same defaults**: HTTP 9000, HTTPS 9443, tunnel 8000, data under `/data`.

## Alternatives

- Native API only + a separate shim service: duplicate auth/RBAC, more moving parts.
- Reusing the reference API as our only API: locks UI and future features into its
  shapes and quirks.

## Consequences

- Two DTO sets to maintain; mitigated by keeping compat DTOs thin and well tested.
- Compatibility is explicit and measurable (coverage table), not implied.
