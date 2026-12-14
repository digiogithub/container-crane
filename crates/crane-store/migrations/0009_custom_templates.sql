-- Custom templates (compatible `/api/custom_templates`); files live under
-- <data>/custom_templates/{id}. `variables` is the JSON array clients send; `git` is a
-- JSON GitConfig for templates kept in a repository.
CREATE TABLE custom_templates (
    id                 INTEGER PRIMARY KEY,
    title              TEXT NOT NULL,
    description        TEXT NOT NULL DEFAULT '',
    note               TEXT NOT NULL DEFAULT '',
    logo               TEXT NOT NULL DEFAULT '',
    platform           INTEGER NOT NULL DEFAULT 1,
    template_type      INTEGER NOT NULL,
    entry_point        TEXT NOT NULL,
    created_by_user_id INTEGER NOT NULL,
    variables          TEXT NOT NULL DEFAULT '[]',
    is_compose_format  INTEGER NOT NULL DEFAULT 0,
    git                TEXT,
    created_at         INTEGER NOT NULL DEFAULT (unixepoch())
);
