-- Pages in a comic, counted by the scanner.
ALTER TABLE editions ADD COLUMN page_count INTEGER;

-- How far each person is in each ebook or comic. Apart from `progress`, which counts time
-- and is what apps made for audiobooks understand.
CREATE TABLE reading (
    user_id     TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    edition_id  TEXT NOT NULL REFERENCES editions (id) ON DELETE CASCADE,
    -- Written and read by the reader; the server only keeps it.
    location    TEXT NOT NULL,
    -- How much of the book, from 0 to 1.
    fraction    REAL NOT NULL CHECK (fraction >= 0 AND fraction <= 1),
    finished    INTEGER NOT NULL CHECK (finished IN (0, 1)),
    -- When the person was at this place, by the server's clock.
    updated_at  INTEGER NOT NULL,
    started_at  INTEGER NOT NULL,
    finished_at INTEGER,
    PRIMARY KEY (user_id, edition_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX reading_by_edition ON reading (edition_id);

-- Everything begun or finished, heard or read.
CREATE VIEW activity AS
    SELECT user_id, edition_id, finished, updated_at FROM progress WHERE position_ms > 0 OR finished
    UNION ALL
    SELECT user_id, edition_id, finished, updated_at FROM reading WHERE fraction > 0 OR finished;
