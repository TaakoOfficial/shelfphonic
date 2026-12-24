-- Addresses that are told about things that happen. The address may hold a token and the
-- secret signs what is sent, so both are sealed with secrets.key. See
-- docs/decisions/0033-webhooks.md.
CREATE TABLE webhooks (
    id            TEXT PRIMARY KEY,
    name          TEXT NOT NULL,
    url           BLOB NOT NULL,
    secret        BLOB NOT NULL,
    events        TEXT NOT NULL,
    enabled       INTEGER NOT NULL,
    created_at    INTEGER NOT NULL,
    last_at       INTEGER,
    last_event    TEXT,
    last_ok       INTEGER,
    last_status   INTEGER,
    last_error    TEXT,
    last_attempts INTEGER
) STRICT;
