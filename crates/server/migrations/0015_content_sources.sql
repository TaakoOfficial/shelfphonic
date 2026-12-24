-- Sources of free books. See docs/decisions/0019-content-sources.md.

-- Which sources an administrator has turned on. None until then.
CREATE TABLE content_providers (
    id      TEXT PRIMARY KEY,
    enabled INTEGER NOT NULL DEFAULT 0
) STRICT, WITHOUT ROWID;

-- The one folder of a library that added books are written to. NULL until chosen.
ALTER TABLE libraries ADD COLUMN added_books_folder TEXT;

ALTER TABLE users ADD COLUMN can_add_books INTEGER NOT NULL DEFAULT 0;

-- The queue of books being fetched, and what became of them.
CREATE TABLE content_downloads (
    id           TEXT PRIMARY KEY,
    provider     TEXT NOT NULL,
    item_id      TEXT NOT NULL,
    title        TEXT NOT NULL,
    authors      TEXT NOT NULL,
    library_id   TEXT NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
    requested_by TEXT REFERENCES users (id) ON DELETE SET NULL,
    state        TEXT NOT NULL DEFAULT 'queued'
                 CHECK (state IN ('queued', 'downloading', 'done', 'failed', 'cancelled')),
    error        TEXT,
    -- The folder the book was put in, once it was.
    folder       TEXT,
    bytes        INTEGER NOT NULL DEFAULT 0,
    files_done   INTEGER NOT NULL DEFAULT 0,
    files_total  INTEGER NOT NULL DEFAULT 0,
    -- Cleared from the list. Kept a while so that the daily limit still counts it.
    hidden       INTEGER NOT NULL DEFAULT 0,
    created_at   INTEGER NOT NULL,
    -- When fetching last began, for the daily limit.
    started_at   INTEGER,
    finished_at  INTEGER
) STRICT;
CREATE INDEX content_downloads_by_date ON content_downloads (created_at);
CREATE UNIQUE INDEX content_downloads_active ON content_downloads (provider, item_id, library_id)
    WHERE state IN ('queued', 'downloading');
