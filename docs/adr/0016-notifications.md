# 0016 — Persistent notifications and outbound channels

Status: Accepted (2026-12-14).

## Context

Until now notifications were the UI's toasts plus a per-tab history of the last 50
(`sessionStorage`). Events that happen on the server while nobody is looking (an
environment going down, a stack deployment failing in the background, a git stack whose
auto-update keeps failing, a scheduled S3 backup failing) were only visible in the
server log, the stack status or the backup status. Operators also want them in a chat.

## Decision

- **Store** (migration `0016_notifications.sql`, ADR 0002): `notifications` (id, time,
  level `info|warning|error`, dotted `kind`, title, message, optional environment, optional
  in-app link). Ids use `AUTOINCREMENT` so they are never reused after pruning.
- **Read state**: one row per user, `notification_reads.last_read_id`; everything up to it
  is read. "Mark all read" moves the mark to the newest id; it never moves backwards. A
  per-row read table was rejected: it grows with users × events for no gain, since the
  panel lists newest first and reading is "up to here".
- **Retention**: on every insert, notifications older than 90 days are deleted and only
  the newest 10,000 are kept (`NOTIFICATION_RETENTION_SECS`, `NOTIFICATION_KEEP_MAX`).
  Events are rare, so the cost of the two indexed deletes is negligible and no extra job
  is needed.
- **Visibility**: a notification with an environment is visible to the users with any
  access to it (the same check as the environment list, ADR 0007); one without an
  environment is visible to administrators only. When an environment is deleted its
  notifications lose the environment (`ON DELETE SET NULL`) and become
  administrator-only, because a new environment may reuse the id.
- **Producers** call `crate::notify::notify(state, NewNotification)`, which stores the
  event and spawns the deliveries; it never fails or blocks the producer beyond the
  insert. Current producers:
  - snapshot job: `environment.down` / `environment.up`, only on a change of status
    (the snapshot upsert reports the transition atomically);
  - background stack operations: `stack.deploy_failed` (status ERROR);
  - git auto-update: `stack.auto_update_failed`, once until a check succeeds again (an
    in-memory set; a restart may notify a persisting failure once more);
  - scheduled S3 backup: `backup.s3_failed` (manual runs report to the caller instead).
  Docker event-stream watchers are out of scope.
- **API** (native, `/api/crane`, camelCase JSON): `GET /notifications?before=&limit=&unread=&level=`
  (newest first, `limit` ≤ 200, `level` is a minimum), `GET /notifications/unread-count`,
  `POST /notifications/read {"upTo": id}` (or `{}` for all), and administrator CRUD on
  `/notification-channels[/{id}]` plus `POST /notification-channels/{id}/test`.
- **Channels** (administrator-managed webhooks): name, URL, format (`generic` JSON with
  every field, `slack` `{"text"}`, `discord` `{"content"}`, `google_chat` `{"text"}` with the
  headline in bold (amended 2026-12-15), chat text capped at 1,900 characters), minimum level, optional kinds filter (empty: all), enabled, and the last
  delivery time, success and error. Delivery is a POST with a 10 s timeout, no redirects,
  run in spawned tasks; failures are logged with `tracing` and stored on the channel.
  The error text never includes the URL.
- **Secret handling**: webhook URLs usually embed a token. The URL is encrypted with the
  instance key in `secrets` (like registry passwords, so backup re-keying covers it);
  the API only ever returns `url_hint` (scheme, host and port). An update without a URL
  keeps the stored one; a new URL replaces and deletes the old secret. URLs with
  user-info are refused.
- **UI**: the top bar bell shows the server unread count (polled every 30 s while the
  tab is visible, and on focus) plus the tab's unread toasts; the panel has an "Events"
  list (server) and a "This tab" list (the existing toast history). Settings ›
  Notifications manages channels.

## Consequences

- Channel URLs may point anywhere the server can reach, including internal addresses:
  only administrators can create channels, the same trust as registries and S3 targets.
- Polling costs one cheap COUNT query per tab every 30 s.

## Alternatives (deferred)

- Server-sent events or a websocket for live push: polling is enough for a badge; SSE
  can replace the poll later without changing the store or the API.
- E-mail delivery: needs SMTP configuration and per-user preferences; a generic webhook
  can feed an e-mail relay meanwhile.
- Per-user subscriptions and muting: not needed while visibility follows access.
