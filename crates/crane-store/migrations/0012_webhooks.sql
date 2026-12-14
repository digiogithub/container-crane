-- Service webhooks: a secret token that force-updates one Swarm service.
CREATE TABLE webhooks (
    id             INTEGER PRIMARY KEY,
    token          TEXT NOT NULL UNIQUE,
    resource_id    TEXT NOT NULL,
    environment_id INTEGER NOT NULL REFERENCES environments(id) ON DELETE CASCADE,
    registry_id    INTEGER NOT NULL DEFAULT 0,
    kind           INTEGER NOT NULL,
    UNIQUE (environment_id, resource_id, kind)
);
