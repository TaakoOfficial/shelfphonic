-- A WebDAV folder for backup copies, mail that bounces, and the language of mail. See
-- docs/decisions/0031-backup-uploads.md and 0041-outgoing-email.md.

-- At most one row. The password is sealed with secrets.key.
CREATE TABLE backup_webdav (
    id         INTEGER PRIMARY KEY CHECK (id = 1),
    address    TEXT NOT NULL,
    username   TEXT NOT NULL,
    password   BLOB,
    prune      INTEGER NOT NULL CHECK (prune IN (0, 1)),
    updated_at INTEGER NOT NULL
) STRICT;

-- Addresses that mail did not reach, in lower case. While `blocked`, nothing is sent to one.
CREATE TABLE email_bounces (
    address  TEXT PRIMARY KEY,
    source   TEXT NOT NULL CHECK (source IN ('refused', 'report')),
    code     TEXT,
    detail   TEXT NOT NULL,
    blocked  INTEGER NOT NULL CHECK (blocked IN (0, 1)),
    first_at INTEGER NOT NULL,
    last_at  INTEGER NOT NULL,
    times    INTEGER NOT NULL
) STRICT;

-- The names of messages sent lately, so that only a report about one of them is believed.
CREATE TABLE email_sent (
    message_id TEXT PRIMARY KEY,
    address    TEXT NOT NULL,
    send_id    TEXT,
    sent_at    INTEGER NOT NULL
) STRICT;
CREATE INDEX email_sent_by_time ON email_sent (sent_at);

-- At most one row: the mailbox that bounce reports arrive in, read over IMAP.
CREATE TABLE bounce_mailbox (
    id           INTEGER PRIMARY KEY CHECK (id = 1),
    host         TEXT NOT NULL,
    port         INTEGER NOT NULL CHECK (port BETWEEN 1 AND 65535),
    security     TEXT NOT NULL CHECK (security IN ('tls', 'none')),
    username     TEXT NOT NULL,
    password     BLOB NOT NULL,
    folder       TEXT NOT NULL,
    enabled      INTEGER NOT NULL CHECK (enabled IN (0, 1)),
    uid_validity INTEGER,
    last_uid     INTEGER NOT NULL DEFAULT 0,
    checked_at   INTEGER,
    error        TEXT,
    updated_at   INTEGER NOT NULL
) STRICT;

-- The language mail to an account is written in. No row means English.
CREATE TABLE email_languages (
    user_id  TEXT PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    language TEXT NOT NULL CHECK (language IN ('en', 'es', 'fr', 'de'))
) STRICT;
