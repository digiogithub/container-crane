-- Stacks (compose, swarm, kubernetes). Files live under <data>/compose/<id>/.
CREATE TABLE stacks (
    id             INTEGER PRIMARY KEY,
    name           TEXT NOT NULL,
    stack_type     INTEGER NOT NULL,            -- 1 swarm, 2 compose, 3 kubernetes (compatible codes)
    environment_id INTEGER NOT NULL REFERENCES environments(id) ON DELETE CASCADE,
    entry_point    TEXT NOT NULL DEFAULT 'docker-compose.yml',
    env            TEXT NOT NULL DEFAULT '[]',  -- JSON [{name, value}]
    status         INTEGER NOT NULL DEFAULT 3,  -- 1 active, 2 inactive, 3 deploying, 4 error
    status_message TEXT NOT NULL DEFAULT '',
    namespace      TEXT,
    swarm_id       TEXT,
    created_by     TEXT NOT NULL DEFAULT '',
    created_at     INTEGER NOT NULL DEFAULT (unixepoch()),
    updated_by     TEXT NOT NULL DEFAULT '',
    updated_at     INTEGER NOT NULL DEFAULT 0,
    git            TEXT,                        -- JSON git config, NULL for file-based stacks
    webhook        TEXT,                        -- webhook UUID
    UNIQUE (environment_id, name)
);
