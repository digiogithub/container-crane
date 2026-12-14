-- Ownership of Docker resources (compatible "resource controls", ADR 0007).
-- users, teams and sub_resource_ids are JSON arrays.
CREATE TABLE resource_controls (
    id                  INTEGER PRIMARY KEY,
    resource_type       INTEGER NOT NULL,
    resource_id         TEXT NOT NULL,
    public              INTEGER NOT NULL DEFAULT 0,
    administrators_only INTEGER NOT NULL DEFAULT 0,
    users               TEXT NOT NULL DEFAULT '[]',
    teams               TEXT NOT NULL DEFAULT '[]',
    sub_resource_ids    TEXT NOT NULL DEFAULT '[]',
    created_at          INTEGER NOT NULL DEFAULT (unixepoch()),
    UNIQUE (resource_type, resource_id)
);
