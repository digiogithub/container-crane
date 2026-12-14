-- Kubernetes namespace access for users without environment-management rights.
CREATE TABLE namespace_access (
    environment_id INTEGER NOT NULL REFERENCES environments(id) ON DELETE CASCADE,
    namespace      TEXT NOT NULL,
    subject_kind   TEXT NOT NULL CHECK (subject_kind IN ('user', 'team')),
    subject_id     INTEGER NOT NULL,
    PRIMARY KEY (environment_id, namespace, subject_kind, subject_id)
);
