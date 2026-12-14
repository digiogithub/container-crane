-- Async edge agents (ADR 0010): commands waiting for the agent's next command poll,
-- and the Docker snapshot its patches apply to.
CREATE TABLE edge_async_commands (
    id INTEGER PRIMARY KEY,
    environment_id INTEGER NOT NULL REFERENCES environments(id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    op TEXT NOT NULL,
    value TEXT NOT NULL,
    -- Unix nanoseconds, strictly increasing per environment: the agent acknowledges
    -- everything up to the timestamp it sends back.
    created_ns INTEGER NOT NULL
);
CREATE INDEX edge_async_commands_env ON edge_async_commands(environment_id, created_ns);

CREATE TABLE edge_async_snapshots (
    environment_id INTEGER PRIMARY KEY REFERENCES environments(id) ON DELETE CASCADE,
    -- The last full Docker snapshot exactly as the agent sent it (its hash is checked).
    baseline TEXT NOT NULL,
    -- The baseline with the latest patch applied.
    current TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);
