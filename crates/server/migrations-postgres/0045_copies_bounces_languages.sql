-- As migrations/0045_copies_bounces_languages.sql.

-- At most one row. The password is sealed with secrets.key.
CREATE TABLE backup_webdav (
    id         BIGINT PRIMARY KEY CHECK (id = 1),
    address    TEXT COLLATE "C" NOT NULL,
    username   TEXT COLLATE "C" NOT NULL,
    password   BYTEA,
    prune      BOOLEAN NOT NULL,
    updated_at BIGINT NOT NULL
);

-- Addresses that mail did not reach, in lower case. While `blocked`, nothing is sent to one.
CREATE TABLE email_bounces (
    address  TEXT COLLATE "C" PRIMARY KEY,
    source   TEXT COLLATE "C" NOT NULL CHECK (source IN ('refused', 'report')),
    code     TEXT COLLATE "C",
    detail   TEXT COLLATE "C" NOT NULL,
    blocked  BOOLEAN NOT NULL,
    first_at BIGINT NOT NULL,
    last_at  BIGINT NOT NULL,
    times    BIGINT NOT NULL
);

-- The names of messages sent lately, so that only a report about one of them is believed.
CREATE TABLE email_sent (
    message_id TEXT COLLATE "C" PRIMARY KEY,
    address    TEXT COLLATE "C" NOT NULL,
    send_id    TEXT COLLATE "C",
    sent_at    BIGINT NOT NULL
);
CREATE INDEX email_sent_by_time ON email_sent (sent_at);

-- At most one row: the mailbox that bounce reports arrive in, read over IMAP.
CREATE TABLE bounce_mailbox (
    id           BIGINT PRIMARY KEY CHECK (id = 1),
    host         TEXT COLLATE "C" NOT NULL,
    port         BIGINT NOT NULL CHECK (port BETWEEN 1 AND 65535),
    security     TEXT COLLATE "C" NOT NULL CHECK (security IN ('tls', 'none')),
    username     TEXT COLLATE "C" NOT NULL,
    password     BYTEA NOT NULL,
    folder       TEXT COLLATE "C" NOT NULL,
    enabled      BOOLEAN NOT NULL,
    uid_validity BIGINT,
    last_uid     BIGINT NOT NULL DEFAULT 0,
    checked_at   BIGINT,
    error        TEXT COLLATE "C",
    updated_at   BIGINT NOT NULL
);

-- The language mail to an account is written in. No row means English.
CREATE TABLE email_languages (
    user_id  TEXT COLLATE "C" PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    language TEXT COLLATE "C" NOT NULL CHECK (language IN ('en', 'es', 'fr', 'de'))
);
