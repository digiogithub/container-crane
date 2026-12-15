# ADR 0019: Project resources and project alert channels

- Status: Accepted
- Date: 2026-12-15
- Extends: ADR 0016 (notifications), ADR 0018 (projects)

## Context

A project (ADR 0018) groups whole namespaces. Teams asked for two things:

1. Grouping only some workloads of a namespace (a shared namespace holds several
   applications).
2. Letting the leader of a team that works on a project send that project's alerts to
   their own chat (Google Chat, Slack, Discord, any webhook), next to the global
   channels the administrators manage. One event may go to several channels.

Until now no event was about a project, and only administrators managed channels.

## Decision

### Resources per namespace

`projects.resources` (JSON) lists picked workloads as `{namespace, kind, name}`, with
`kind` in `deployment`, `statefulset`, `daemonset` and `cronjob`. A namespace with no
picked resource still contributes everything, so existing projects are unchanged. The
editor offers "All resources" or "Pick resources" per namespace.

Picked workloads bring the objects that belong to them, matched in the browser
(`web/src/lib/project-scope.ts`):

- pods whose labels match the workload's pod template, or job pods named after the cron
  job;
- services whose selector matches those labels, and ingresses that route to them;
- events about the workload, its replica sets or jobs, and its pods.

Namespace-restricted users still see only the namespaces granted to them; picked
resources in other namespaces are dropped from what they receive.

### Project health watcher

A background task (`project_watch.rs`) checks every project once a minute. It notifies
three kinds of event, each carrying `project_id` and `namespace`:

| Kind | Level | When |
|------|-------|------|
| `workload.degraded` | warning | A covered workload stays below its desired replicas for 3 checks (about 3 minutes). Short dips during rolling updates stay quiet. |
| `workload.recovered` | info | A degraded workload is back. |
| `job.failed` | error | A job of a covered cron job fails. For whole namespaces, any job that fails. |

Its state lives in memory:

- After a restart, a workload that is still degraded is reported again.
- Jobs that had already failed before the restart are not reported again.

### Notifications carry project and namespace

`notifications` gets `project_id` and `namespace` columns. The bell hides a notification
about a namespace from users who are restricted to other namespaces. Notifications without
a namespace, such as an environment going down, stay visible to everyone with access to
the environment.

### Project channels

`notification_channels` gets `project_id` (cascade on project delete) and `created_by`.
Channel names are now unique per project instead of globally. Delivery works like this:

- Global channels (`project_id` NULL) behave as before.
- A project channel takes its own project's events, and the `environment.*` events of
  the project's environment. It applies the same level and kind filters as any channel.
- An event goes to every channel that takes it, so one event can reach a global channel
  and several project channels.

**Who manages a project's channels.** Administrators, and the leaders of a team that has
access to the project's environment through a team role binding. If that binding is
namespace-restricted, the team must also have a namespace grant inside the project. Only
grants made to the team count; a leader's personal access does not.

The API endpoints:

- `GET /api/crane/projects/managed` lists the projects the caller manages and the
  namespaces they reach.
- `/api/crane/projects/{id}/channels[/{channel}[/test]]` is the CRUD for a project's
  channels, with at most 20 per project.

**Which namespaces a channel carries.** This is checked again on every delivery, against
the creator's current leadership and grants. A channel stops sending when its creator
stops leading the team, and it never carries namespaces the creator cannot see.

### Delivery limited to public addresses

Leaders are not administrators, so their webhooks must not turn the server into a proxy
towards the cluster, the cloud metadata endpoint or loopback.

1. **When the URL is saved** (non-administrators only), these are refused:
   - private, loopback, link-local and other reserved address literals;
   - single-label host names, and names under `.local`, `.localhost`, `.internal`,
     `.svc` or `.cluster.local`.
2. **On every delivery** to any project channel, the server resolves the host and
   refuses it if any of its addresses is not public. The request is then pinned to the
   resolved addresses, which defeats DNS rebinding. Redirects are not followed and no
   proxy is used.

Global channels keep reaching internal addresses: administrators manage them.

## Consequences

- Migration 0022 is additive, except for `notification_channels`, which is rebuilt to
  drop the global `UNIQUE (name)`. Its rows are kept.
- Each project adds a few list calls per namespace every minute against its cluster.
- The watcher does not run for environments it cannot reach. Those are already reported
  as `environment.down`.
- A project channel cannot target a webhook on a private network. That webhook has to be
  a global channel, which only administrators can create.
