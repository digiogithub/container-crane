-- Tags on environment groups (environments in the group inherit them for matching).
CREATE TABLE environment_group_tags (
    group_id INTEGER NOT NULL REFERENCES environment_groups(id) ON DELETE CASCADE,
    tag_id   INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    PRIMARY KEY (group_id, tag_id)
);
