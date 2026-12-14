# 0013 — Backup and restore

Status: Accepted (2026-12-14)

## Context

Operators expect the compatible `POST /api/backup` (download an archive, optionally
password-protected) and `POST /api/restore` (upload it on a fresh install). Our data
directory holds an SQLite database whose secrets are encrypted with the instance key
(ADR 0002), stack files (`compose/`), custom templates (`custom_templates/`) and
the HTTPS certificate (`certs/`). The instance
key may live outside the data directory (`--secret-key-file`, e.g. a Kubernetes Secret),
so a restore cannot assume the target's key equals the source's.

## Decision

- **Archive**: gzipped tar with `crane.db` (a consistent copy made with `VACUUM INTO`),
  `secret.key` (the source instance key), `compose/`, `custom_templates/` and `certs/`. With a password, the
  archive is sealed: `CRANEBK1 | salt | nonce | XChaCha20-Poly1305(Argon2id(password))`.
  The format is our own; archives from the reference product are not accepted (migrate
  those with `--import-portainer`, ADR 0009, after extracting them).
- **Backup**: administrators only. An unencrypted archive contains the instance key and
  therefore every stored credential; the UI recommends a password.
- **Restore**: only on a fresh instance, with the same checks as the first
  administrator (no administrator, setup window open, setup token). The archive is
  unpacked into `<data>/.restore` (only the entries above, no links, size-capped,
  no path escapes), its database is migrated, it must contain an administrator, and its
  secrets are re-encrypted from the archive key to this instance's key (the session
  signing key is regenerated). The archive key is then discarded, the restore is marked
  ready and the process exits; the supervisor (compose `restart: unless-stopped`,
  Kubernetes) starts it again, and startup moves the current files to
  `<data>/.pre-restore-<unix time>` before moving the staged ones in.
- No hot swap of the open database: restarting is simpler and leaves no half-restored
  state in memory.

## Consequences

- A restored instance keeps users, environments, stacks, registries and settings, and
  works with whatever instance key the target was configured with.
- Running without a supervisor (`cargo run`), the server must be started again by hand
  after a restore; it says so in the log.
- The previous files stay on disk until an operator removes them.
