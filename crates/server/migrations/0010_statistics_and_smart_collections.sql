-- Saved rules whose books are worked out whenever they are asked for, so there is nothing
-- to keep in step. One library each, like other lists (ADR 0009). Without an owner,
-- everyone with the library sees it.
CREATE TABLE smart_collections (
    id          TEXT PRIMARY KEY,
    library_id  TEXT NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
    owner_id    TEXT REFERENCES users (id) ON DELETE CASCADE,
    name        TEXT NOT NULL,
    description TEXT,
    rules       TEXT NOT NULL,
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL
) STRICT;
CREATE INDEX smart_collections_by_library ON smart_collections (library_id, owner_id);
CREATE INDEX smart_collections_by_owner ON smart_collections (owner_id);

-- The words the full-text index holds and how many books have each. A view of the index
-- itself, so it is always current. Search uses it to correct misspelled words.
CREATE VIRTUAL TABLE works_terms USING fts5vocab (works_fts, 'row');
