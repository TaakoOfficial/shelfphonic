-- One row for each account with two-step sign-in, or in the middle of setting it up.
CREATE TABLE totp (
    user_id      TEXT PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    -- The shared secret, encrypted with the key in secrets.key.
    secret       BLOB NOT NULL,
    -- NULL until a first code shows that the authenticator has the secret.
    confirmed_at INTEGER,
    -- The time step of the last code accepted. No code from it or before works again.
    last_step    INTEGER NOT NULL DEFAULT 0,
    -- Wrong codes since the last right one, and until when codes are refused.
    failed_codes INTEGER NOT NULL DEFAULT 0,
    locked_until INTEGER NOT NULL DEFAULT 0,
    created_at   INTEGER NOT NULL
) STRICT;

CREATE TABLE recovery_codes (
    user_id   TEXT NOT NULL REFERENCES totp (user_id) ON DELETE CASCADE,
    code_hash TEXT NOT NULL,
    PRIMARY KEY (user_id, code_hash)
) STRICT, WITHOUT ROWID;
