-- Sending books to e-readers by email. See docs/decisions/0041-outgoing-email.md.

CREATE TABLE ereader_devices (
    id         TEXT PRIMARY KEY,
    user_id    TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    name       TEXT NOT NULL,
    address    TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    UNIQUE (user_id, address)
) STRICT;

-- What was sent and how it went. The device and the title are copied, so that the history
-- reads the same after either is gone.
CREATE TABLE ereader_sends (
    id          TEXT PRIMARY KEY,
    user_id     TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    edition_id  TEXT NOT NULL,
    title       TEXT NOT NULL,
    device      TEXT NOT NULL,
    address     TEXT NOT NULL,
    state       TEXT NOT NULL CHECK (state IN ('queued', 'sending', 'accepted', 'failed')),
    error       TEXT,
    created_at  INTEGER NOT NULL,
    finished_at INTEGER
) STRICT;
CREATE INDEX ereader_sends_by_user ON ereader_sends (user_id, created_at);
