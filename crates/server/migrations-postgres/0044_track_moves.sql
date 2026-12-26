-- As migrations/0044_track_moves.sql.

CREATE TABLE track_moves (
    edition_id TEXT COLLATE "C" NOT NULL REFERENCES editions (id) ON DELETE CASCADE,
    revision   BIGINT NOT NULL,
    made_at    BIGINT NOT NULL,
    old_tracks TEXT COLLATE "C" NOT NULL,
    new_tracks TEXT COLLATE "C" NOT NULL,
    PRIMARY KEY (edition_id, revision)
);
