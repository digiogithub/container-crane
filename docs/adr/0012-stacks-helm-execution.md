# 0012 — Executing compose stacks and Helm

Status: Accepted (2026-12-14)

## Context

Stacks are compose files (standalone or Swarm) or Kubernetes manifests, from an editor,
an upload or a git repository (with auto-update via polling or webhook). Helm charts are
installed, upgraded and rolled back. Re-implementing `docker compose` semantics or Helm
templating/release storage in Rust would be a large, risky project with little payoff.

## Decision

- **Compose (standalone)**: run the official `docker compose` CLI plugin as a
  subprocess (`docker compose -p <name> -f ... up -d --remove-orphans`), with `DOCKER_HOST`
  pointing at the target engine (direct socket/TCP, or a local forward we create to the
  agent/tunnel). Project name, env file and working dir follow the reference layout
  (`/data/compose/{id}`). Output streamed to the UI.
- **Swarm stacks**: `docker stack deploy` via the CLI, same mechanism.
- **Kubernetes manifests**: native — parse multi-document YAML and apply with
  **server-side apply** through kube-rs (`DynamicObject` + discovery), field manager
  `container-crane`, prune by a stack label. No `kubectl` needed.
- **Helm**: run the `helm` binary (v3/v4) as a subprocess with a generated, short-lived
  kubeconfig for the target cluster and the user's permissions; parse `--output json`.
  Repositories managed per environment/user.
  Implementation (amended 2026-12-14): the kubeconfig carries a 15-minute TokenRequest
  token of the user's ServiceAccount (`crane-user-{id}`, the kubectl shell's, with
  bindings reconciled from the user's access, ADR 0007), so Kubernetes enforces the
  same limits as everywhere else (Helm release secrets included: users without secret
  access cannot read releases). Each call runs in a fresh 0700 home with a cleared
  environment, a timeout and an output cap. Chart sources are limited to the global
  repository (`--helm-repository` / `HelmRepositoryURL`, empty by default) and the
  user's own repositories, which must serve an `index.yaml`; `--atomic` and explicit
  `list` state filters keep the arguments valid for Helm 3 and 4.
- **Git**: `gix` (gitoxide) for clone/fetch with HTTPS/SSH credentials, falling back to
  the `git` binary if a feature is missing; polling scheduler + webhook endpoint
  (`/api/stacks/webhooks/{uuid}`).
- Subprocesses: run with a clean environment, timeouts, cancellation, output size caps;
  binaries pinned in the image; their versions shown in `/api/crane/system/info`.

## Alternatives

- Native compose implementation: revisit if the CLI dependency becomes a problem
  (e.g. for a pure agent-less remote engine). Not for v1.
- `kubectl apply` subprocess: native SSA via kube-rs is cleaner and testable.

## Consequences

- The image must include `docker` CLI + compose plugin and `helm`; the binary alone
  (outside the image) degrades gracefully: stack/Helm features report the missing tool.
