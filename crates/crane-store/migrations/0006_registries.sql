-- Container registries; the password lives encrypted in `secrets`.
CREATE TABLE registries (
    id              INTEGER PRIMARY KEY,
    name            TEXT NOT NULL UNIQUE,
    kind            INTEGER NOT NULL,
    url             TEXT NOT NULL,
    base_url        TEXT NOT NULL DEFAULT '',
    username        TEXT NOT NULL DEFAULT '',
    password_secret INTEGER REFERENCES secrets(id) ON DELETE SET NULL,
    created_at      INTEGER NOT NULL DEFAULT (unixepoch())
);
