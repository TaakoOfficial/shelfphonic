-- How an audiobook's files were ordered before each change, so that times a player still
-- reports in an old order can be moved. See docs/decisions/0042-audiobook-tools.md.
CREATE TABLE track_moves (
    edition_id TEXT NOT NULL REFERENCES editions (id) ON DELETE CASCADE,
    revision   INTEGER NOT NULL,
    made_at    INTEGER NOT NULL,
    old_tracks TEXT NOT NULL,     -- JSON, [[file id, length or null], ...]
    new_tracks TEXT NOT NULL,
    PRIMARY KEY (edition_id, revision)
) STRICT, WITHOUT ROWID;
