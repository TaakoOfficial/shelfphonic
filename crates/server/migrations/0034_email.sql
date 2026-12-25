-- Outgoing mail, the addresses accounts can be written to, and password recovery. See
-- docs/decisions/0041-outgoing-email.md.

-- At most one row. The password is sealed with secrets.key.
CREATE TABLE email_settings (
    id                INTEGER PRIMARY KEY CHECK (id = 1),
    host              TEXT NOT NULL,
    port              INTEGER NOT NULL CHECK (port BETWEEN 1 AND 65535),
    security          TEXT NOT NULL CHECK (security IN ('tls', 'starttls', 'none')),
    username          TEXT,
    password          BLOB,
    from_address      TEXT NOT NULL,
    from_name         TEXT NOT NULL,
    enabled           INTEGER NOT NULL CHECK (enabled IN (0, 1)),
    max_attachment_mb INTEGER NOT NULL CHECK (max_attachment_mb BETWEEN 1 AND 100),
    updated_at        INTEGER NOT NULL
) STRICT;

-- `address` is one the person showed they can read, and the only one mail about the account
-- goes to. `pending` waits for its code, of which only a hash is kept.
CREATE TABLE account_emails (
    user_id         TEXT PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    address         TEXT,
    pending         TEXT,
    code_hash       TEXT,
    code_expires_at INTEGER,
    code_tries      INTEGER NOT NULL DEFAULT 0,
    -- Confirmation mails sent since `sent_since`, so that nobody can be flooded with them.
    sent            INTEGER NOT NULL DEFAULT 0,
    sent_since      INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX account_emails_by_address ON account_emails (address COLLATE NOCASE);

-- What a person asked to be told. No row means nothing.
CREATE TABLE notification_preferences (
    user_id          TEXT PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    request_answered INTEGER NOT NULL CHECK (request_answered IN (0, 1)),
    new_episodes     INTEGER NOT NULL CHECK (new_episodes IN (0, 1))
) STRICT;

-- Links that set a new password. Only a hash of the token is kept. A used one stays for a
-- day, so that the number asked for can be limited.
CREATE TABLE password_resets (
    token_hash TEXT PRIMARY KEY,
    user_id    TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    used_at    INTEGER
) STRICT, WITHOUT ROWID;
CREATE INDEX password_resets_by_user ON password_resets (user_id, created_at);
