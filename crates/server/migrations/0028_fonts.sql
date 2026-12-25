-- Fonts a person has added for reading. Private to them, and kept here rather than as files
-- so that backups hold them and they go when the account does. See docs/decisions/0036-reading-comfort-and-goals.md.
CREATE TABLE fonts (
    id         TEXT PRIMARY KEY,
    user_id    TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    name       TEXT NOT NULL,
    format     TEXT NOT NULL CHECK (format IN ('ttf', 'otf', 'woff')),
    size       INTEGER NOT NULL CHECK (size > 0),
    data       BLOB NOT NULL,
    created_at INTEGER NOT NULL
) STRICT;
CREATE INDEX fonts_by_owner ON fonts (user_id);
