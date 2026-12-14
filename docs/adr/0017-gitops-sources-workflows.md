# 0017 — GitOps sources and workflows

Status: Accepted (2026-12-14).

## Context

The reference (2.45) adds a GitOps API: **sources** (stored Git repositories with their
credentials, access rules, a check interval and a health status) and **workflows** (the
stacks deployed from them, with a source / artifact / target status). Existing clients
and the reference UI list, create, test and delete sources and read workflows through
`/api/gitops/*`. Our Git stacks (ADR 0012) keep their repository settings per stack.

## Decision

- **Sources are stored** in `gitops_sources` (migration `0018`): name (unique), URL,
  username, password (encrypted in `secrets`), TLS skip-verify, check interval, owner,
  access (`administratorsOnly`, `public`, user and team ids), status
  (`unknown|healthy|error`), last error and last successful check. Only `git` sources
  exist; `helm` and `oci` are not offered.
- **Stacks are linked by URL, not by id.** A Git stack uses a source when their
  repository URLs are equal after normalisation (scheme and host lower-cased, trailing
  `/` and `.git` removed). Stacks keep their own credentials and settings, so the
  stack API and its auto-update (ADR 0012) are unchanged and a source can be added or
  removed without touching deployments. A source in use (by a stack or a custom
  template) cannot be deleted (409).
- **Existing repositories become sources.** Whenever the GitOps API is used, every Git
  stack URL without a source gets one (named after the repository path, owned by the
  stack's creator, private: administrators and the owner only), with the stack's
  credentials copied into a new secret. This mirrors the reference's migration and is
  idempotent.
- **Access.** Administrators see every source. Others see sources that are not
  `administratorsOnly` and are public, theirs, or grant them (user or team). Only the
  owner or an administrator edits, deletes or tests with overridden settings; anyone who
  sees a source may test its stored settings and preview files with it. Only
  administrators change access (`PUT /sources/{id}/access`) or create
  `administratorsOnly` sources.
- **Health.** A check is `git ls-remote` of the default branch with the stored
  credentials. It runs on create, on update, on `POST .../test` (stored settings only),
  and every `interval` from the background job that already drives stack auto-updates.
  A check updates status, error and `lastSync`.
- **Workflows are a view over Git stacks**, one workflow (and one artifact) per stack,
  id = stack id, visible when the stack is (ADR 0007). Phases: *source* = the linked
  source's status (error if the stack's last auto-update check failed); *artifact* =
  the stack status (active → healthy, deploying → syncing, error → error, stopped →
  paused); *target* = the environment's last snapshot (up → healthy, down → error,
  none → unknown). The workflow status is the worst phase (error > syncing > paused >
  unknown > healthy). Edge stack workflows do not exist (no edge stacks yet).
- **File preview** (`POST /gitops/repo/file/preview`) clones the repository (or a
  source's, with its stored credentials) shallowly into a temporary directory and
  returns the file, at most 1 MiB, refusing paths that leave the repository.

## Consequences

- No change to stack storage or behaviour; the GitOps API is additive and can be
  removed without a migration of stacks.
- A stack whose credentials differ from its source's keeps working with its own; the
  source's health reflects the source's credentials only.
- Copying stack credentials into sources duplicates a secret; deleting the source
  deletes its copy only.
