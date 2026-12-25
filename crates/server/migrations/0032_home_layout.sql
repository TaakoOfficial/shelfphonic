-- The order of the sections on each person's home page, and which are hidden. A person
-- without a row has the default. See docs/decisions/0038-home-and-recommendations.md.
CREATE TABLE home_layouts (
    user_id    TEXT PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    sections   TEXT NOT NULL, -- JSON
    updated_at INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
