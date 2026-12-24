-- Highlights, notes and bookmarks a person keeps in an ebook or comic. Private to them.
-- A place in running text is a chapter and a stretch of characters in it, kept together with
-- the words themselves and what surrounds them, so that it can be found again if the file
-- changes. A place in a PDF or comic is a page. See docs/decisions/0034-annotations.md.
CREATE TABLE annotations (
    id           TEXT PRIMARY KEY,
    user_id      TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    edition_id   TEXT NOT NULL REFERENCES editions (id) ON DELETE CASCADE,
    kind         TEXT NOT NULL CHECK (kind IN ('highlight', 'bookmark')),
    page         INTEGER CHECK (page >= 1),
    chapter      INTEGER CHECK (chapter >= 0),
    chapter_path TEXT,
    start_offset INTEGER CHECK (start_offset >= 0),
    end_offset   INTEGER,
    quote        TEXT,
    prefix       TEXT,
    suffix       TEXT,
    heading      TEXT,
    colour       TEXT CHECK (colour IN ('yellow', 'green', 'blue', 'pink')),
    note         TEXT NOT NULL,
    created_at   INTEGER NOT NULL,
    updated_at   INTEGER NOT NULL,
    CHECK ((page IS NULL) <> (chapter IS NULL)),
    CHECK ((kind = 'highlight') = (colour IS NOT NULL))
) STRICT;
CREATE INDEX annotations_by_owner ON annotations (user_id, edition_id);
CREATE INDEX annotations_by_edition ON annotations (edition_id);
CREATE UNIQUE INDEX annotations_one_bookmark_a_page ON annotations (user_id, edition_id, page)
    WHERE page IS NOT NULL;
