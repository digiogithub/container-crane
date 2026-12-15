# 0014 — MCP server for user agents

Status: Accepted (2026-12-14)

## Context

Users want to connect their AI agents (Claude Code and other Model Context Protocol
clients) to container-crane to see the state of their environments, read logs and
manage workloads, without handing the agent a kubeconfig or a Docker socket. The agent
must never get more power than the person who connects it.

## Decision

- **Endpoint**: `/mcp` on the same listeners as the API, MCP Streamable HTTP transport,
  served by the official Rust SDK (`rmcp`), stateless (no MCP sessions; JSON responses).
  One URL works behind the chart's ingress and the compose install.
- **Authentication**: an API key (`X-API-Key`, or `Authorization: Bearer <key>`) or a
  JWT in `Authorization`. The UI session cookie is not accepted on `/mcp`, so a web
  page cannot drive it from a browser (no CSRF or DNS-rebinding path); hence rmcp's
  Host allow-list is not needed and is disabled. Requests without a credential get 401,
  and so do requests whose credential the API refuses (amended 2026-12-15: checked
  against `/api/users/me` before the exchange, so a client with a wrong key fails to
  connect instead of connecting and failing on every tool).
- **Authorization by construction**: every tool calls our own HTTP API in process
  (the same axum router) with the caller's credential. RBAC, environment and namespace
  scoping, resource ownership, security settings and the activity log apply exactly as
  for the REST API; the MCP layer adds no authorization logic of its own. Activity
  entries carry the `mcp` origin.
- **Tools** return compact JSON (only the fields an agent needs; logs as text with a
  bounded tail) to keep agent context small:
  - read: environments and their status, containers (list, inspect, logs, stats),
    Swarm services (list, logs), stacks (list, details, file), Kubernetes pods (list,
    logs), workloads, events, Helm releases;
  - management: container start/stop/restart/kill/remove, stack start/stop/redeploy,
    service force update and scale, Kubernetes deployment scale/restart and pod delete.
  Management tools carry MCP annotations (`destructiveHint`, `idempotentHint`) so
  clients ask before running them.
- **Settings** (administrators, `PUT /api/settings`): `McpEnabled` (default true) turns
  the endpoint off (404); `McpWriteTools` (default true) is the global upper limit for
  management tools.
- **Management tools are opt-in** (amended 2026-12-14, owner's decision; replaces the
  original "on for everyone by default"): nobody gets them until an administrator grants
  them to an account role (all administrators, all standard users), a team or an
  individual user (`/api/crane/mcp/write-grants`; Settings → Instance for roles and
  teams, Settings → Users per user). A user has them when `McpWriteTools` is on and any
  grant matches them; tools they lack are neither listed nor callable. RBAC still
  applies to every call made with them. Grants are stored in `mcp_write_grants` and
  removed with their user or team. Existing installations lose management tools on
  upgrade until an administrator grants them (safer default).

## Alternatives

- A separate stdio binary talking to the API: needs a local install per user and
  duplicates the HTTP client; remote HTTP is what agents support best today. A stdio
  shim can be added later on top of the same tools if asked for.
- Implementing tools directly against the engine/cluster clients: faster, but every
  tool would have to re-implement authorization, ownership filtering and auditing.
- Per-key scopes (read-only API keys): useful, but API keys have no scopes yet; the
  global write switch covers the main need until keys gain scopes.

## Consequences

- New tools are cheap: one function that maps arguments to API calls and trims the
  response.
- In-process calls add a little overhead (JSON encode/decode); negligible next to
  engine and cluster latency.
- The MCP protocol evolves quickly; `rmcp` is pinned in the workspace and upgraded
  deliberately.
