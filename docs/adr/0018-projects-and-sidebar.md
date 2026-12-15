# 0018 — Projects and a per-user sidebar

Status: Accepted (2026-12-15)

## Context

Teams on a shared cluster work on one application at a time. On the first production
install (an application spread over a staging and a production namespace), developers
only read logs, restart workloads, delete pods and sometimes open a console; deployments
come from CI. The generic Kubernetes pages make them pick an environment and a namespace
and jump between Deployments, Pods and Events. The owner asked for a sidebar section per
project, like the old demo section, visible only to the people who work on it, and for a
sidebar that each user can fold and trim.

## Decision

- **Projects** are a native object (`projects` table, `/api/crane/projects`): a name, a
  description, one Kubernetes environment, 1 to 50 namespaces and up to 20 links
  (`http`/`https` only: repository, pipeline, log stream). Administrators manage them
  (Settings → Projects).
- **Visibility follows namespace access (ADR 0007)**; projects grant nothing. A user sees
  a project when they have a role on its environment and, if their roles are
  namespace-scoped, at least one of its namespaces is granted to them; they get only
  those namespaces. Environment-wide roles and administrators see all of it.
- **The project page** (`/projects/{id}`) shows, across its namespaces, deployments and
  stateful sets (ready count, rolling restart by stamping the pod template as `kubectl
  rollout restart` does), pods (status, logs, console, delete), ingress hosts as links
  and the latest warning events. Every call goes through the Kubernetes proxy, so the
  usual permission and namespace checks apply (a restart is a `PATCH`, which needs
  `resource.create`).
- **Sidebar layout is a browser preference**: sections with entries (Docker,
  Kubernetes, Templates, Projects) fold, and a "Customize menu" mode hides entries.
  Stored in `localStorage` per user id (`crane.sidebar.<id>`), so people sharing a
  browser keep their own layout. Settings cannot be hidden; the current page stays
  visible even when hidden or folded. Hiding is cosmetic: it never changes access.
- Component demos are listed only in development builds.

## Alternatives

- Store the sidebar layout on the server (per user): follows the user across browsers,
  but needs an API and migrations for a cosmetic setting. Rejected for now; easy to add
  later behind the same store.
- Projects as a filter preset of the Kubernetes pages: less code, but keeps the
  navigation people asked to avoid.
- Projects that grant access to their namespaces: would duplicate namespace access and
  make two places to audit.

## Consequences

- A project shows nothing to someone without namespace access: grant access first, then
  the project appears.
- An Operator (environment-wide, no `resource.create`) sees the project but cannot
  restart through it; Standard users can. A restart permission separate from `create`
  would need a finer permission model.
