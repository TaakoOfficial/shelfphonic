-- Passwords for reading apps, which can only send a username and password with each
-- request. They are generated and long, so a fast hash is enough, as for refresh tokens.
CREATE TABLE app_passwords (
    id           TEXT PRIMARY KEY,
    user_id      TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    name         TEXT NOT NULL,
    hash         TEXT NOT NULL UNIQUE,
    created_at   INTEGER NOT NULL,
    last_used_at INTEGER
) STRICT;
CREATE INDEX app_passwords_by_user ON app_passwords (user_id);
