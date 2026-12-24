-- Books people ask for. See docs/decisions/0022-book-requests.md.

CREATE TABLE book_requests (
    id         TEXT PRIMARY KEY,
    user_id    TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    title      TEXT NOT NULL,
    author     TEXT NOT NULL,
    kind       TEXT NOT NULL CHECK (kind IN ('audiobook', 'ebook')),
    note       TEXT,
    state      TEXT NOT NULL DEFAULT 'open' CHECK (state IN ('open', 'declined', 'fulfilled')),
    -- Why it was declined.
    reason     TEXT,
    -- The book that answered it, where one was chosen.
    work_id    TEXT REFERENCES works (id) ON DELETE SET NULL,
    created_at INTEGER NOT NULL,
    closed_at  INTEGER
) STRICT;
CREATE INDEX book_requests_by_person ON book_requests (user_id, state);
CREATE INDEX book_requests_by_state ON book_requests (state, created_at);
CREATE INDEX book_requests_by_work ON book_requests (work_id);
-- The same book is not asked for twice at once by one person.
CREATE UNIQUE INDEX book_requests_open ON book_requests (user_id, kind, lower(title), lower(author))
    WHERE state = 'open';
