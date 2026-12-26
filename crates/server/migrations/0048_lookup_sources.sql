-- More than one source of book details, and the ages they suggest. See
-- docs/decisions/0049-lookup-sources.md.
-- Each source says for itself when to slow down. What was held here lasts minutes.
DROP TABLE match_pause;
CREATE TABLE match_pause (
    source TEXT PRIMARY KEY,
    until  INTEGER NOT NULL
) STRICT;

-- An age a source gives for a book, waiting for an administrator. It limits nothing by itself.
CREATE TABLE rating_suggestions (
    work_id   TEXT NOT NULL REFERENCES works (id) ON DELETE CASCADE,
    source    TEXT NOT NULL,
    age       INTEGER NOT NULL CHECK (age BETWEEN 0 AND 18),
    -- The words of the source that the age was read from.
    statement TEXT NOT NULL,
    dismissed INTEGER NOT NULL DEFAULT 0,
    found_at  INTEGER NOT NULL,
    PRIMARY KEY (work_id, source)
) STRICT, WITHOUT ROWID;

-- MOBI and AZW3 books can be marked for adults only, which was not read. Forgetting when
-- they were last changed makes the next scan read them again.
UPDATE media_files SET modified_ms = -1 WHERE format IN ('mobi', 'azw3');
