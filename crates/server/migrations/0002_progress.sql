-- How far each person is in each recording. Belongs to the edition, because a position in
-- one narrator's recording means nothing in another's.
CREATE TABLE progress (
    user_id     TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    edition_id  TEXT NOT NULL REFERENCES editions (id) ON DELETE CASCADE,
    position_ms INTEGER NOT NULL CHECK (position_ms >= 0),
    finished    INTEGER NOT NULL CHECK (finished IN (0, 1)),
    -- When the person was at this position, by the server's clock.
    updated_at  INTEGER NOT NULL,
    PRIMARY KEY (user_id, edition_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX progress_by_edition ON progress (edition_id);
