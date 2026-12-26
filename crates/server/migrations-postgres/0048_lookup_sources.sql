-- More than one source of book details, and the ages they suggest. See
-- docs/decisions/0049-lookup-sources.md.
-- Each source says for itself when to slow down. What was held here lasts minutes.
DROP TABLE match_pause;
CREATE TABLE match_pause (
    source TEXT COLLATE "C" PRIMARY KEY,
    until  BIGINT NOT NULL
);

-- An age a source gives for a book, waiting for an administrator. It limits nothing by itself.
CREATE TABLE rating_suggestions (
    work_id   TEXT COLLATE "C" NOT NULL REFERENCES works (id) ON DELETE CASCADE,
    source    TEXT COLLATE "C" NOT NULL,
    age       BIGINT NOT NULL CHECK (age BETWEEN 0 AND 18),
    -- The words of the source that the age was read from.
    statement TEXT COLLATE "C" NOT NULL,
    dismissed BOOLEAN NOT NULL DEFAULT FALSE,
    found_at  BIGINT NOT NULL,
    PRIMARY KEY (work_id, source)
);

-- MOBI and AZW3 books can be marked for adults only, which was not read. Forgetting when
-- they were last changed makes the next scan read them again.
UPDATE media_files SET modified_ms = -1 WHERE format IN ('mobi', 'azw3');
