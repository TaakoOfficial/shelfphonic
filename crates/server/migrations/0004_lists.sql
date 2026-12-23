-- Collections are shared and have no owner. Playlists belong to one person.
CREATE TABLE lists (
    id          TEXT PRIMARY KEY,
    library_id  TEXT NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
    owner_id    TEXT REFERENCES users (id) ON DELETE CASCADE,
    name        TEXT NOT NULL,
    description TEXT,
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL
) STRICT;
CREATE INDEX lists_by_library ON lists (library_id, owner_id);
CREATE INDEX lists_by_owner ON lists (owner_id);

CREATE TABLE list_items (
    list_id    TEXT NOT NULL REFERENCES lists (id) ON DELETE CASCADE,
    edition_id TEXT NOT NULL REFERENCES editions (id) ON DELETE CASCADE,
    position   INTEGER NOT NULL,
    PRIMARY KEY (list_id, edition_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX list_items_by_edition ON list_items (edition_id);
