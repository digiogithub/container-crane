-- Helm chart repositories a user added for themselves.
CREATE TABLE helm_user_repositories (
    id      INTEGER PRIMARY KEY,
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    url     TEXT NOT NULL,
    UNIQUE (user_id, url)
);
