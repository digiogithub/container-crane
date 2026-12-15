-- Projects (ADR 0018): a named view over some namespaces of a Kubernetes environment,
-- listed in the sidebar of the users who can reach those namespaces.
CREATE TABLE projects (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    name           TEXT NOT NULL UNIQUE,
    description    TEXT NOT NULL DEFAULT '',
    environment_id INTEGER NOT NULL REFERENCES environments(id) ON DELETE CASCADE,
    namespaces     TEXT NOT NULL DEFAULT '[]',
    links          TEXT NOT NULL DEFAULT '[]',
    created_at     INTEGER NOT NULL DEFAULT (unixepoch())
);
