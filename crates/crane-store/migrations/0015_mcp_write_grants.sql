-- Who may use the MCP management (write) tools (ADR 0014, amended 2026-12-14). Off for
-- everyone unless granted to the user, one of their teams or their account role
-- ('role': 1 administrator, 2 standard user). The global McpWriteTools setting caps it.
CREATE TABLE mcp_write_grants (
    subject_kind TEXT    NOT NULL CHECK (subject_kind IN ('user', 'team', 'role')),
    subject_id   INTEGER NOT NULL,
    created_at   INTEGER NOT NULL DEFAULT (unixepoch()),
    PRIMARY KEY (subject_kind, subject_id)
);

-- User and team ids can be reused: drop their grants with them.
CREATE TRIGGER mcp_write_grants_user_deleted AFTER DELETE ON users
BEGIN
    DELETE FROM mcp_write_grants WHERE subject_kind = 'user' AND subject_id = OLD.id;
END;

CREATE TRIGGER mcp_write_grants_team_deleted AFTER DELETE ON teams
BEGIN
    DELETE FROM mcp_write_grants WHERE subject_kind = 'team' AND subject_id = OLD.id;
END;
