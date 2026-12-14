-- Persistent notifications (ADR 0016). Server-side events such as an environment going
-- down or a stack deployment failing. A notification with an environment is visible to
-- the users with access to it; one without is visible to administrators only. When the
-- environment is deleted the notification becomes administrator-only (its id may be
-- reused by a new environment, whose users must not see it).
CREATE TABLE notifications (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    ts             INTEGER NOT NULL DEFAULT (unixepoch()),
    level          TEXT    NOT NULL CHECK (level IN ('info', 'warning', 'error')),
    kind           TEXT    NOT NULL,
    title          TEXT    NOT NULL,
    message        TEXT    NOT NULL DEFAULT '',
    environment_id INTEGER REFERENCES environments(id) ON DELETE SET NULL,
    link           TEXT
);
CREATE INDEX notifications_ts ON notifications (ts);
CREATE INDEX notifications_environment ON notifications (environment_id);

-- Read state: every notification with an id up to last_read_id is read for the user.
CREATE TABLE notification_reads (
    user_id      INTEGER PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    last_read_id INTEGER NOT NULL
);

-- Outbound webhooks (administrator-managed). The URL often embeds a token: it is kept
-- encrypted in `secrets` and only url_hint (scheme and host) is shown.
CREATE TABLE notification_channels (
    id                INTEGER PRIMARY KEY,
    name              TEXT    NOT NULL UNIQUE,
    url_secret        INTEGER NOT NULL,
    url_hint          TEXT    NOT NULL,
    format            TEXT    NOT NULL CHECK (format IN ('generic', 'slack', 'discord')),
    min_level         TEXT    NOT NULL CHECK (min_level IN ('info', 'warning', 'error')),
    -- JSON array of kinds; empty: every kind.
    kinds             TEXT    NOT NULL DEFAULT '[]',
    enabled           INTEGER NOT NULL DEFAULT 1,
    last_delivery_at  INTEGER,
    last_delivery_ok  INTEGER,
    last_error        TEXT    NOT NULL DEFAULT ''
);
