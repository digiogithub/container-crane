-- Projects pick resources per namespace, and get their own notification channels
-- (ADR 0019). Additive only: existing projects keep "every resource" and existing
-- channels stay global.

-- JSON array of {namespace, kind, name}. A namespace with no entry contributes all of
-- its resources; one with entries contributes only those.
ALTER TABLE projects ADD COLUMN resources TEXT NOT NULL DEFAULT '[]';

-- Notifications about a project (routing to its channels) and the namespace they concern
-- (visibility for namespace-restricted users).
ALTER TABLE notifications ADD COLUMN project_id INTEGER REFERENCES projects(id) ON DELETE SET NULL;
ALTER TABLE notifications ADD COLUMN namespace TEXT;

-- Channels: global (project_id NULL, administrators) or of one project (its team
-- leaders). Names are unique per project. SQLite cannot drop the column-level UNIQUE on
-- name in place: rebuild the table, keeping every row.
CREATE TABLE notification_channels_new (
    id                INTEGER PRIMARY KEY,
    name              TEXT    NOT NULL,
    url_secret        INTEGER NOT NULL,
    url_hint          TEXT    NOT NULL,
    format            TEXT    NOT NULL CHECK (format IN ('generic', 'slack', 'discord', 'google_chat')),
    min_level         TEXT    NOT NULL CHECK (min_level IN ('info', 'warning', 'error')),
    kinds             TEXT    NOT NULL DEFAULT '[]',
    enabled           INTEGER NOT NULL DEFAULT 1,
    last_delivery_at  INTEGER,
    last_delivery_ok  INTEGER,
    last_error        TEXT    NOT NULL DEFAULT '',
    project_id        INTEGER REFERENCES projects(id) ON DELETE CASCADE,
    created_by        INTEGER
);
INSERT INTO notification_channels_new
    (id, name, url_secret, url_hint, format, min_level, kinds, enabled, last_delivery_at, last_delivery_ok, last_error)
    SELECT id, name, url_secret, url_hint, format, min_level, kinds, enabled,
           last_delivery_at, last_delivery_ok, last_error
    FROM notification_channels;
DROP TABLE notification_channels;
ALTER TABLE notification_channels_new RENAME TO notification_channels;
CREATE UNIQUE INDEX notification_channels_name ON notification_channels (COALESCE(project_id, 0), name);
CREATE INDEX notification_channels_project ON notification_channels (project_id);
