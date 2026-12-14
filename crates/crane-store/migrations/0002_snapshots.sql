-- Latest snapshot per environment (status + summary counts for dashboards).
CREATE TABLE environment_snapshots (
    environment_id INTEGER PRIMARY KEY REFERENCES environments(id) ON DELETE CASCADE,
    status         INTEGER NOT NULL,          -- 1 up, 2 down (compatible codes)
    taken_at       INTEGER NOT NULL,
    data           TEXT NOT NULL DEFAULT '{}', -- JSON summary
    error          TEXT NOT NULL DEFAULT ''
);
