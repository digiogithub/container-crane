-- GitOps sources (ADR 0017): stored Git repositories with access rules and health.
CREATE TABLE gitops_sources (
    id                  INTEGER PRIMARY KEY,
    name                TEXT NOT NULL UNIQUE,
    url                 TEXT NOT NULL,
    username            TEXT NOT NULL DEFAULT '',
    password_secret     INTEGER REFERENCES secrets(id) ON DELETE SET NULL,
    tls_skip_verify     INTEGER NOT NULL DEFAULT 0,
    interval_text       TEXT NOT NULL DEFAULT '',
    owner_id            INTEGER REFERENCES users(id) ON DELETE SET NULL,
    administrators_only INTEGER NOT NULL DEFAULT 0,
    public              INTEGER NOT NULL DEFAULT 0,
    user_ids            TEXT NOT NULL DEFAULT '[]',
    team_ids            TEXT NOT NULL DEFAULT '[]',
    status              TEXT NOT NULL DEFAULT 'unknown',
    status_error        TEXT NOT NULL DEFAULT '',
    last_sync           INTEGER NOT NULL DEFAULT 0,
    created_at          INTEGER NOT NULL DEFAULT (unixepoch())
);
