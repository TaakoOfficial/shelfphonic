-- What an app password opens: the OPDS catalogue, or KOReader's progress sync. Never both.
ALTER TABLE app_passwords ADD COLUMN purpose TEXT NOT NULL DEFAULT 'opds'
    CHECK (purpose IN ('opds', 'koreader'));

-- The last place each KOReader device reported for each document. A document is KOReader's
-- own identifier and need not be a book that is here.
CREATE TABLE koreader_places (
    user_id    TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    document   TEXT NOT NULL,
    device_id  TEXT NOT NULL,
    device     TEXT NOT NULL,
    -- KOReader's own description of the place, given back as it came.
    progress   TEXT NOT NULL,
    percentage REAL NOT NULL CHECK (percentage >= 0 AND percentage <= 1),
    -- When it arrived: the protocol does not say when the person was there.
    updated_at INTEGER NOT NULL,
    -- Set when the person forgets their place; kept so that a repeat is known as one.
    forgotten  INTEGER NOT NULL DEFAULT 0 CHECK (forgotten IN (0, 1)),
    PRIMARY KEY (user_id, document, device_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX koreader_places_by_age ON koreader_places (user_id, updated_at);
CREATE INDEX koreader_places_by_document ON koreader_places (document);

-- The two ways KOReader can identify an ebook, for each one here.
CREATE TABLE koreader_files (
    file_id     TEXT PRIMARY KEY REFERENCES media_files (id) ON DELETE CASCADE,
    -- The file as it was when these were worked out.
    size        INTEGER NOT NULL,
    modified_ms INTEGER NOT NULL,
    -- MD5 of samples of the content ("binary" matching), and of the file name.
    content     TEXT NOT NULL,
    name        TEXT NOT NULL
) STRICT, WITHOUT ROWID;
CREATE INDEX koreader_files_by_content ON koreader_files (content);
CREATE INDEX koreader_files_by_name ON koreader_files (name);
