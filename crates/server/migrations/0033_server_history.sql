-- What the administrator's dashboard keeps about the server, for as long as
-- SHELFPHONIC_HISTORY_DAYS says. Nothing here names an account, a book or an address.

-- One row for each minute in which something was sent.
CREATE TABLE server_traffic (
    at                    INTEGER PRIMARY KEY,
    sent_bytes            INTEGER NOT NULL,
    peak_bytes_per_second INTEGER NOT NULL
) STRICT;

-- Requests that failed. `route` is the pattern that matched, never the address asked for.
CREATE TABLE server_failures (
    id     INTEGER PRIMARY KEY,
    at     INTEGER NOT NULL,
    method TEXT NOT NULL,
    route  TEXT NOT NULL,
    status INTEGER NOT NULL,
    code   TEXT,
    stream INTEGER NOT NULL
) STRICT;
CREATE INDEX server_failures_by_time ON server_failures (at);
