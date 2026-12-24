-- Looking up many books: one run for each person, one row for each book in it.
CREATE TABLE match_runs (
    id              TEXT PRIMARY KEY,
    user_id         TEXT NOT NULL UNIQUE REFERENCES users (id) ON DELETE CASCADE,
    state           TEXT NOT NULL CHECK (state IN ('looking', 'done', 'cancelled')),
    apply_confident INTEGER NOT NULL,
    -- Set while Open Library can't be asked, with what to tell the person.
    note            TEXT,
    not_before      INTEGER NOT NULL DEFAULT 0,
    attempts        INTEGER NOT NULL DEFAULT 0,
    -- When the worker last did something for it, so that runs take turns.
    served_at       INTEGER NOT NULL DEFAULT 0,
    created_at      INTEGER NOT NULL
) STRICT;

-- Set when Open Library says to slow down. It holds every run, and outlives them.
CREATE TABLE match_pause (
    id    INTEGER PRIMARY KEY CHECK (id = 1),
    until INTEGER NOT NULL
) STRICT;

CREATE TABLE match_items (
    run_id        TEXT NOT NULL REFERENCES match_runs (id) ON DELETE CASCADE,
    work_id       TEXT NOT NULL REFERENCES works (id) ON DELETE CASCADE,
    position      INTEGER NOT NULL,
    state         TEXT NOT NULL DEFAULT 'waiting'
                  CHECK (state IN ('waiting', 'proposed', 'unmatched', 'applied', 'skipped', 'failed')),
    -- What Open Library said, as JSON, and whether it met the strict rule.
    proposal      TEXT,
    confident     INTEGER NOT NULL DEFAULT 0,
    note          TEXT,
    -- A cover still to be fetched for this book, and whether it may replace one.
    cover_id      INTEGER,
    cover_replace INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (run_id, work_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX match_items_by_state ON match_items (run_id, state, position);
CREATE INDEX match_items_by_work ON match_items (work_id);
CREATE INDEX match_items_covers ON match_items (run_id) WHERE cover_id IS NOT NULL;

-- When each book was last looked up, so that the next run starts with the others.
CREATE TABLE match_tried (
    work_id TEXT PRIMARY KEY REFERENCES works (id) ON DELETE CASCADE,
    at      INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
