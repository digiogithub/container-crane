-- Google Chat incoming webhooks as a channel format (ADR 0016 amendment). SQLite cannot
-- change a CHECK constraint in place: rebuild the table (nothing references it).
CREATE TABLE notification_channels_new (
    id                INTEGER PRIMARY KEY,
    name              TEXT    NOT NULL UNIQUE,
    url_secret        INTEGER NOT NULL,
    url_hint          TEXT    NOT NULL,
    format            TEXT    NOT NULL CHECK (format IN ('generic', 'slack', 'discord', 'google_chat')),
    min_level         TEXT    NOT NULL CHECK (min_level IN ('info', 'warning', 'error')),
    -- JSON array of kinds; empty: every kind.
    kinds             TEXT    NOT NULL DEFAULT '[]',
    enabled           INTEGER NOT NULL DEFAULT 1,
    last_delivery_at  INTEGER,
    last_delivery_ok  INTEGER,
    last_error        TEXT    NOT NULL DEFAULT ''
);
INSERT INTO notification_channels_new
    SELECT id, name, url_secret, url_hint, format, min_level, kinds, enabled,
           last_delivery_at, last_delivery_ok, last_error
    FROM notification_channels;
DROP TABLE notification_channels;
ALTER TABLE notification_channels_new RENAME TO notification_channels;
