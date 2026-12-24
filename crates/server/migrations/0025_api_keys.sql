-- Keys that scripts send to /api/v1. They are 256 random bits, so a fast hash is enough,
-- as for refresh tokens. See docs/decisions/0032-api-keys.md.
CREATE TABLE api_keys (
    id           TEXT PRIMARY KEY,
    user_id      TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    name         TEXT NOT NULL,
    hash         TEXT NOT NULL UNIQUE,
    read_only    INTEGER NOT NULL,
    -- The passkey of the sign-in that made it, which counts as its second step.
    passkey_id   TEXT,
    created_at   INTEGER NOT NULL,
    expires_at   INTEGER,
    last_used_at INTEGER
) STRICT;
CREATE INDEX api_keys_by_user ON api_keys (user_id);
