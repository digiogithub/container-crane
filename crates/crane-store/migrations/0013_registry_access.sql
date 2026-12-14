-- Who may use a registry's credentials on one environment. A registry with no row for
-- an environment is usable there by everyone allowed to use registries; a row with
-- empty lists limits it to administrators.
CREATE TABLE registry_access (
    registry_id    INTEGER NOT NULL REFERENCES registries(id) ON DELETE CASCADE,
    environment_id INTEGER NOT NULL REFERENCES environments(id) ON DELETE CASCADE,
    users          TEXT NOT NULL DEFAULT '[]',
    teams          TEXT NOT NULL DEFAULT '[]',
    namespaces     TEXT NOT NULL DEFAULT '[]',
    PRIMARY KEY (registry_id, environment_id)
);
