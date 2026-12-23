-- When a person first opened a recording, and when they finished it.
ALTER TABLE progress ADD COLUMN started_at INTEGER NOT NULL DEFAULT 0;
ALTER TABLE progress ADD COLUMN finished_at INTEGER;
UPDATE progress SET started_at = updated_at, finished_at = CASE WHEN finished THEN updated_at END;

-- False from the moment a refresh token is replaced until its replacement is seen in use.
-- Until then the client may never have received the reply. See ADR 0003.
ALTER TABLE sessions ADD COLUMN rotation_seen INTEGER NOT NULL DEFAULT 1;

-- One stretch of listening in an app. `id` is also the secret in a playback address, so
-- the server's own are random.
CREATE TABLE listening_sessions (
    id              TEXT PRIMARY KEY,
    user_id         TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    edition_id      TEXT NOT NULL REFERENCES editions (id) ON DELETE CASCADE,
    -- The sign-in that may stream through this session. NULL for listening reported
    -- afterwards, which can never stream.
    auth_session_id TEXT REFERENCES sessions (id) ON DELETE SET NULL,
    device          TEXT NOT NULL,     -- JSON, as the app described itself
    player          TEXT NOT NULL,
    -- The listener's own calendar day when the app knows it, otherwise the UTC day.
    day             TEXT NOT NULL,
    start_ms        INTEGER NOT NULL,
    position_ms     INTEGER NOT NULL,
    listened_ms     INTEGER NOT NULL,
    started_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL,
    closed_at       INTEGER
) STRICT;
CREATE INDEX listening_sessions_by_user ON listening_sessions (user_id, updated_at);
CREATE INDEX listening_sessions_by_edition ON listening_sessions (edition_id);
CREATE INDEX listening_sessions_by_sign_in ON listening_sessions (auth_session_id);

CREATE TABLE bookmarks (
    user_id    TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    edition_id TEXT NOT NULL REFERENCES editions (id) ON DELETE CASCADE,
    seconds    INTEGER NOT NULL CHECK (seconds >= 0),
    title      TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, edition_id, seconds)
) STRICT, WITHOUT ROWID;
CREATE INDEX bookmarks_by_edition ON bookmarks (edition_id);

-- With these columns the index alone answers what lists of a whole library ask, without
-- reading each row from somewhere else on the disk.
DROP INDEX works_by_added;
CREATE INDEX works_by_added ON works (library_id, created_at, id, sort_title);
DROP INDEX editions_by_work;
CREATE INDEX editions_by_work ON editions (work_id, kind, id);
