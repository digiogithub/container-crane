# 0007 — Authorization model (RBAC)

Status: Accepted (2026-12-14)

## Context

The reference product's CE edition has administrators and standard users, team leaders,
per-environment access for users/teams, and "resource controls" (ownership of a
container/stack/volume: public, administrators only, or restricted to users/teams). Its
business edition adds roles (Environment administrator, Operator, Helpdesk, Standard
user, Read-only user) and Kubernetes namespace access. We want the richer model in OSS,
while still answering CE-style API calls.

## Decision

- **Global role**: `admin` or `user` (maps to the compatible `Role` 1/2). Admins bypass
  all checks. An optional `edge_admin` is not planned.
- **Teams** with members and **team leaders** (leaders manage membership of their team).
- **Scoped role bindings**: `(subject = user|team, scope = environment|environment_group,
  role)`. Built-in roles, each a set of permissions (`docker.container.read`,
  `docker.container.exec`, `k8s.namespace.write`, `stack.deploy`, `registry.use`, …):
  - Environment administrator — everything in the scope, incl. environment settings.
  - Operator — operate existing workloads (start/stop/restart, logs, exec, scale) but not
    create/delete them.
  - Helpdesk — read everything, logs, no exec, no mutations.
  - Standard user — create and manage their own resources (ownership applies).
  - Read-only — read everything except secrets.
  Custom roles are a later feature; the permission strings are stable from v1.
- A user's effective permissions in an environment = union of their direct bindings and
  their teams' bindings (environment binding overrides group binding when both exist).
- **Resource ownership** (compat "resource controls"): containers, services, volumes,
  networks, secrets, configs and stacks may be owned/shared. For "Standard user" the
  ownership filters what they see and can change; higher roles ignore it.
  Implementation (amended 2026-12-14): controls live in `resource_controls` (compatible
  `/api/resource_controls`, ids `{env}_{name}` for stacks). In the Docker proxy, a
  Standard user's lists of containers, volumes, networks, services, secrets and configs
  are filtered, and calls on one resource (including exec and attach) are refused unless
  its control, the control of its compose/swarm stack, or the
  `io.portainer.accesscontrol.{public,users,teams}` labels grant access; a resource with
  no grant is visible to administrators and unrestricted roles only. What such a user
  creates (resources, stacks) is private to them. Images, tasks and system calls are not
  filtered. Owners may share or make public their resources; only administrators create,
  delete or restrict controls to administrators.
- **Kubernetes**: namespace access lists per environment (users/teams). Users whose
  roles in the environment are all namespace-scoped (Standard user, Read-only user) see
  only granted namespaces plus `default`; Helpdesk, Operator and Environment
  administrator act on the whole environment (amended 2026-12-14). Enforced by our
  API layer (the Kubernetes proxy, also used by the downloaded kubeconfig, which
  carries the user's own credential) and, for the web kubectl shell, by a per-user
  ServiceAccount (`crane-user-{id}` in namespace `crane-shell`) with bindings
  generated from our roles on each session (amended 2026-12-14):
  - global or environment administrator → `cluster-admin`;
  - create + delete (Standard user) → `edit`;
  - otherwise `view`, plus `crane-shell-secrets-read` with secret read (Helpdesk) and
    `crane-shell-operate` (exec, pod delete, patch/scale workloads) with operate or
    exec (Operator);
  - namespace-restricted users get RoleBindings only in their namespaces plus
    `default`; others get ClusterRoleBindings.
  Bindings no longer wanted are deleted on the next session, and all of them when
  access is gone. The shell runs in its own non-root pod with a read-only root
  filesystem and a one-hour lifetime, deleted when the websocket closes; never in
  the container-crane container.
- Policy evaluation is a pure function in `crane-core::rbac` (`authorize(subject,
  action, resource) -> Decision`) so it is exhaustively unit-tested. Docker/Kubernetes
  proxy responses are filtered per item for list endpoints.
- Every mutating action is written to the activity log (who, what, scope, result).

### Security settings for regular users (amendment, 2026-12-14)

Each environment stores compatible `SecuritySettings` (bind mounts, privileged mode,
host namespaces, device mapping, capabilities, sysctls, stack management, volume
browser) in its configuration; `PUT /api/endpoints/{id}/settings` (admin) changes them.
They restrict callers who are neither administrators nor holders of
`EnvironmentManage`: the Docker proxy checks container create, exec and service
create/update bodies, and compose stacks check their file (string, upload and git) and
stack management. Defaults allow everything, as the reference does, so existing
installations keep their behaviour. Kubernetes is governed by RBAC alone.

### Registry access per environment (amendment, 2026-12-14)

`PUT /api/endpoints/{id}/registries/{registryId}` stores which users and teams may use a
registry's credentials on an environment (`registry_access`). A registry with no row
for an environment stays usable there by everyone holding `RegistryUse` (our default,
unchanged); a row limits it to the listed users and teams, and an empty row to
administrators, which is the reference product's default. `{"Unrestricted": true}`
removes the row. The rule applies wherever credentials are injected: image pulls and
builds through the Docker proxy, container recreate, service force updates, and
compose stacks (as the stack's last deployer). The importer creates a row for every
environment of every registry, so imported registries keep the source's rule.

## Alternatives

- Embed a policy engine (Casbin, Cedar): powerful but adds a DSL to maintain; our model
  is small and fixed. Cedar remains an option if custom policies are requested.
- CE-only model: simpler, but the brief asks for per-environment/per-resource RBAC.

## Consequences

- Importing CE data maps: admin→admin; standard user with environment access →
  "Standard user" binding on those environments; team access likewise.
- The compatible API returns CE-shaped `UserAccessPolicies`/`TeamAccessPolicies` derived
  from bindings, and accepts them on write (mapped to "Standard user" or the role id
  given when a BE-style `RoleId` is present).
