-- Initial schema. Integer ids everywhere an id is exposed through the compatible API,
-- so imported ids can be preserved (ADR 0002).

CREATE TABLE settings (
    key   TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL -- JSON
);

CREATE TABLE users (
    id             INTEGER PRIMARY KEY,
    username       TEXT NOT NULL UNIQUE COLLATE NOCASE,
    password_hash  TEXT,               -- NULL for SSO-only users
    role           INTEGER NOT NULL,   -- 1 admin, 2 user (compatible codes)
    token_version  INTEGER NOT NULL DEFAULT 0,
    created_at     INTEGER NOT NULL DEFAULT (unixepoch())
);

CREATE TABLE teams (
    id   INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE COLLATE NOCASE
);

CREATE TABLE team_members (
    team_id INTEGER NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    leader  INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (team_id, user_id)
);

-- Pre-authorised SSO emails (ADR 0006). provider NULL = any provider.
CREATE TABLE sso_identities (
    id               INTEGER PRIMARY KEY,
    email_normalized TEXT NOT NULL,
    provider         TEXT,
    user_id          INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    subject          TEXT,             -- provider subject pinned at first login
    created_at       INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE UNIQUE INDEX sso_identities_email_provider ON sso_identities(email_normalized, IFNULL(provider, ''));

-- Explicit, disabled-by-default domain/org rules (ADR 0006).
CREATE TABLE sso_domain_rules (
    id       INTEGER PRIMARY KEY,
    provider TEXT NOT NULL,
    domain   TEXT,
    org      TEXT,
    team_id  INTEGER REFERENCES teams(id) ON DELETE SET NULL,
    enabled  INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE api_keys (
    id          INTEGER PRIMARY KEY,
    user_id     INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    description TEXT NOT NULL DEFAULT '',
    prefix      TEXT NOT NULL,
    digest      TEXT NOT NULL UNIQUE,   -- SHA-256, hex or base64 depending on origin
    created_at  INTEGER NOT NULL DEFAULT (unixepoch()),
    last_used   INTEGER
);

CREATE TABLE environment_groups (
    id          INTEGER PRIMARY KEY,
    name        TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT ''
);
INSERT INTO environment_groups (id, name, description) VALUES (1, 'Unassigned', 'Default group');

CREATE TABLE tags (
    id   INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE
);

CREATE TABLE environments (
    id          INTEGER PRIMARY KEY,
    name        TEXT NOT NULL,
    kind        TEXT NOT NULL,
    url         TEXT NOT NULL,
    public_url  TEXT,
    group_id    INTEGER NOT NULL DEFAULT 1 REFERENCES environment_groups(id),
    config      TEXT NOT NULL DEFAULT '{}', -- JSON: TLS refs, agent settings, snapshot interval
    created_at  INTEGER NOT NULL DEFAULT (unixepoch())
);

CREATE TABLE environment_tags (
    environment_id INTEGER NOT NULL REFERENCES environments(id) ON DELETE CASCADE,
    tag_id         INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    PRIMARY KEY (environment_id, tag_id)
);

CREATE TABLE role_bindings (
    id           INTEGER PRIMARY KEY,
    subject_kind TEXT NOT NULL CHECK (subject_kind IN ('user', 'team')),
    subject_id   INTEGER NOT NULL,
    scope_kind   TEXT NOT NULL CHECK (scope_kind IN ('environment', 'environment_group')),
    scope_id     INTEGER NOT NULL,
    role_id      INTEGER NOT NULL,
    UNIQUE (subject_kind, subject_id, scope_kind, scope_id)
);

-- Encrypted blobs (registry passwords, kubeconfigs, OAuth secrets, ...).
CREATE TABLE secrets (
    id         INTEGER PRIMARY KEY,
    purpose    TEXT NOT NULL,
    ciphertext BLOB NOT NULL
);

CREATE TABLE activity_log (
    id             INTEGER PRIMARY KEY,
    ts             INTEGER NOT NULL DEFAULT (unixepoch()),
    user_id        INTEGER,
    username       TEXT NOT NULL,
    action         TEXT NOT NULL,
    target         TEXT NOT NULL DEFAULT '',
    environment_id INTEGER,
    result         TEXT NOT NULL,
    details        TEXT NOT NULL DEFAULT '{}'
);
CREATE INDEX activity_log_ts ON activity_log(ts);

CREATE TABLE auth_log (
    id       INTEGER PRIMARY KEY,
    ts       INTEGER NOT NULL DEFAULT (unixepoch()),
    username TEXT NOT NULL,
    origin   TEXT NOT NULL DEFAULT '',
    method   TEXT NOT NULL,   -- password, api_key, github, google
    result   TEXT NOT NULL,   -- success, failure
    reason   TEXT NOT NULL DEFAULT ''
);
CREATE INDEX auth_log_ts ON auth_log(ts);
