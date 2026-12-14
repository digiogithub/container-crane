-- SSO sign-ins that matched a domain/organisation rule and await an administrator
-- (ADR 0006). Nothing is created for them until the request is approved.
CREATE TABLE sso_pending (
    id               INTEGER PRIMARY KEY,
    email_normalized TEXT NOT NULL,
    provider         TEXT NOT NULL,
    subject          TEXT NOT NULL,
    rule_id          INTEGER NOT NULL REFERENCES sso_domain_rules(id) ON DELETE CASCADE,
    requested_at     INTEGER NOT NULL DEFAULT (unixepoch()),
    last_seen        INTEGER NOT NULL DEFAULT (unixepoch()),
    UNIQUE (provider, subject)
);
