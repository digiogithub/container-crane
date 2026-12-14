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

## Amendment (2026-12-14): scheduled backups to S3-compatible storage

Refs CRANE-US-0067.

- **Settings** (`backup_s3` setting, administrators): enabled, 5-field cron rule
  (UTC; `@daily`-style shortcuts; our own small parser, `crate::cron`), endpoint,
  region (default `us-east-1`), bucket, key prefix (normalised to end in `/`),
  access key id, secret access key, path-style toggle, optional archive password and
  "keep last N". The secret access key and the password are stored as encrypted
  secrets (the `secrets` table), so a restore re-encrypts them with the target key
  like every other credential. `GET` never returns them (only `secretAccessKeySet` /
  `passwordSet`); a write with an empty or absent secret keeps the stored one.
- **Endpoint**: `https` is required; plain `http` only for loopback hosts. Empty means
  AWS (`https://s3.<region>.amazonaws.com`). No credentials, path or query in the URL.
  Redirects are not followed.
- **Client**: our own SigV4 signer (`crate::sigv4`, `hmac` + `sha2`) over reqwest, not
  the AWS SDK (size, compile time, and we need four operations). Every request signs
  `host`, `x-amz-content-sha256` (the real body hash, no unsigned payloads) and
  `x-amz-date`. Operations: single PUT (S3's single-request limit is 5 GiB, enough for
  our archives; multipart can come later), GET, DELETE and ListObjectsV2 (all pages).
  The signer is tested against the AWS SigV4 test-suite vectors.
- **Archives**: `<prefix>crane-backup-<UTC time>.tar.gz[.enc]`, the same format as the
  download. Retention deletes only objects with that name pattern directly under the
  prefix (newest kept by name, which sorts by time); other objects are never touched.
  A failed retention after a successful upload is reported but the run counts as done.
- **Runs**: one at a time (409 when busy). `POST /api/backup/s3/execute` runs now; a
  scheduler task checks the rule every 20 seconds and runs once in each matching
  minute, also across a restart within that minute (it compares with the stored last
  run). Runs missed while the server was down are not caught up. The last run (time,
  size, key, error, trigger, pruned count) is stored in `backup_s3_status`, and every
  run writes an activity log entry (`BACKUP S3`, `s3://bucket/key`, success/failure;
  user or `scheduler`). Secrets never reach logs or error messages (S3 errors are
  reduced to their `Code: Message`).
- **Restore from S3**: `POST /api/backup/s3/restore` downloads a key and stages it
  exactly like `POST /api/restore`, then restarts. Two ways in: a fresh instance
  (same checks as the first administrator) with the connection details in the body
  (also offered on the first-run screen next to the file upload),
  or an administrator of a running instance with the stored settings. The second
  departs from "restore only on a fresh instance": rolling back a live instance from
  the bucket is the point of keeping archives there, and the existing staging keeps
  the replaced files in `<data>/.pre-restore-<unix time>`.
- The reference product only offers S3 backups in its commercial edition; we follow
  its public field names (`accessKeyID`, `secretAccessKey`, `region`, `bucketName`,
  `s3CompatibleHost`, `password`, `cronRule`, status `Failed`/`TimestampUTC`) and
  add ours (`enabled`, `prefix`, `pathStyle`, `keepLast`, list endpoint).

