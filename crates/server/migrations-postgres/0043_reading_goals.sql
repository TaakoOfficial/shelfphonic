-- WOFF2 fonts are taken too.
ALTER TABLE fonts DROP CONSTRAINT fonts_format_check;
ALTER TABLE fonts ADD CONSTRAINT fonts_format_check CHECK (format IN ('ttf', 'otf', 'woff', 'woff2'));

-- One stretch of reading in the web reader: only time in which someone was doing something.
CREATE TABLE reading_time (
    id         TEXT COLLATE "C" PRIMARY KEY,
    user_id    TEXT COLLATE "C" NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    edition_id TEXT COLLATE "C" NOT NULL REFERENCES editions (id) ON DELETE CASCADE,
    -- The reader's own calendar day.
    day        TEXT COLLATE "C" NOT NULL,
    read_ms    BIGINT NOT NULL CHECK (read_ms >= 0),
    updated_at BIGINT NOT NULL
);
CREATE INDEX reading_time_by_user ON reading_time (user_id, day);
CREATE INDEX reading_time_by_edition ON reading_time (edition_id);

ALTER TABLE goals ADD COLUMN reading_minutes_per_day BIGINT
    CHECK (reading_minutes_per_day BETWEEN 1 AND 1440);

-- PDF books without a cover can now get one from their first page. Forgetting when they were
-- last changed makes the next scan look at them again.
UPDATE media_files SET modified_ms = -1
 WHERE format = 'pdf' AND edition_id IN (
     SELECT e.id FROM editions e JOIN works w ON w.id = e.work_id WHERE w.cover_hash IS NULL);
