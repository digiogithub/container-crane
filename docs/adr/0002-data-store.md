# 0002 — Data store: embedded SQLite via sqlx

Status: Accepted (2026-12-14)

## Context

The reference product stores everything in a single BoltDB file (`/data/portainer.db`)
with JSON values per bucket. We need: a single-file embedded store (no external DB to
operate), relational queries for RBAC and audit logs, safe online backups, schema
migrations, and **integer ids preserved on import** (Terraform state and scripts refer
to environment, stack, user, team and registry ids).

## Decision

- **SQLite** in WAL mode, file `/data/crane.db`, accessed through **`sqlx`** (sqlite
  feature, bundled libsqlite3) using runtime-checked queries (`query_as` with
  `FromRow`), not the compile-time macros, so builds do not need a live database.
- Schema migrations with `sqlx::migrate!` embedded in the binary; applied at startup
  after an automatic copy of the database (`VACUUM INTO /data/backups/...`).
- `INTEGER PRIMARY KEY` ids for every entity exposed through the compatible API, so
  imported ids keep their values. New ids continue after the imported maximum.
- Structured columns for what we query (names, foreign keys, roles, emails); a `JSON`
  text column for flexible, rarely-queried blobs (env settings, snapshot payloads).
- Secrets at rest (registry passwords, git credentials, kubeconfigs, OAuth client
  secrets, TLS keys) are encrypted with XChaCha20-Poly1305 using a key from
  `--secret-key-file` (or a generated `/data/secret.key`, mode 0600).
- Audit/activity logs go to the same database (separate table with retention policy).
- Stack files are stored on disk under `/data/compose/{stackId}/` (same layout as the
  reference product, eases migration and debugging); git checkouts under
  `/data/git/{stackId}/`.

## Alternatives

- **redb / sled** (pure-Rust KV, closest to BoltDB): no SQL for RBAC/audit queries,
  we would re-implement indexes by hand. Rejected.
- **Keep BoltDB format**: would make migration trivial but locks us into the reference
  schema and its JSON shapes. Rejected; we import instead (ADR 0009).
- **PostgreSQL**: optional future backend for HA; not needed for v1. sqlx keeps the door
  open (`Any` is not used; a second impl of the repository traits would be required).
- **rusqlite**: synchronous; would need `spawn_blocking` wrappers. sqlx gives a pool and
  async API with the same SQLite engine.

## Consequences

- Repository traits live in `crane-store`; tests run against `sqlite::memory:`.
- Backups are a consistent `VACUUM INTO` plus the `/data/compose` and `/data/git` trees,
  packed as tar.gz (optionally encrypted) — exposed via `/api/backup`.
