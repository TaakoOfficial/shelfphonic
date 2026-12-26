-- WOFF2 fonts are taken too. SQLite can't change a check, so the table is made again.
CREATE TABLE fonts_new (
    id         TEXT PRIMARY KEY,
    user_id    TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    name       TEXT NOT NULL,
    format     TEXT NOT NULL CHECK (format IN ('ttf', 'otf', 'woff', 'woff2')),
    size       INTEGER NOT NULL CHECK (size > 0),
    data       BLOB NOT NULL,
    created_at INTEGER NOT NULL
) STRICT;
INSERT INTO fonts_new SELECT id, user_id, name, format, size, data, created_at FROM fonts;
DROP TABLE fonts;
ALTER TABLE fonts_new RENAME TO fonts;
CREATE INDEX fonts_by_owner ON fonts (user_id);

-- One stretch of reading in the web reader: only time in which someone was doing something.
CREATE TABLE reading_time (
    id         TEXT PRIMARY KEY,
    user_id    TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    edition_id TEXT NOT NULL REFERENCES editions (id) ON DELETE CASCADE,
    -- The reader's own calendar day.
    day        TEXT NOT NULL,
    read_ms    INTEGER NOT NULL CHECK (read_ms >= 0),
    updated_at INTEGER NOT NULL
) STRICT;
CREATE INDEX reading_time_by_user ON reading_time (user_id, day);
CREATE INDEX reading_time_by_edition ON reading_time (edition_id);

ALTER TABLE goals ADD COLUMN reading_minutes_per_day INTEGER
    CHECK (reading_minutes_per_day BETWEEN 1 AND 1440);

-- PDF books without a cover can now get one from their first page. Forgetting when they were
-- last changed makes the next scan look at them again.
UPDATE media_files SET modified_ms = -1
 WHERE format = 'pdf' AND edition_id IN (
     SELECT e.id FROM editions e JOIN works w ON w.id = e.work_id WHERE w.cover_hash IS NULL);
