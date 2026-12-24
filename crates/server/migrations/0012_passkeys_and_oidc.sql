-- Passkeys. The public key is not a secret; what proves it stays on the person's device.
CREATE TABLE passkeys (
    id            TEXT PRIMARY KEY,
    user_id       TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    name          TEXT NOT NULL,
    -- How the authenticator names it, unique across the server.
    credential_id BLOB NOT NULL UNIQUE,
    -- The public key, signature counter and flags, as JSON.
    credential    TEXT NOT NULL,
    created_at    INTEGER NOT NULL,
    last_used_at  INTEGER
) STRICT;
CREATE INDEX passkeys_by_user ON passkeys (user_id);

-- The one OpenID Connect provider an administrator may set up.
CREATE TABLE oidc_provider (
    id                        INTEGER PRIMARY KEY CHECK (id = 1),
    enabled                   INTEGER NOT NULL,
    issuer                    TEXT NOT NULL,
    client_id                 TEXT NOT NULL,
    -- Encrypted with the key in secrets.key, bound to the issuer. NULL for a public client.
    client_secret             BLOB,
    -- What the button on the sign-in page calls it.
    label                     TEXT NOT NULL,
    -- Whether someone the provider vouches for, and nobody has linked, gets a new account.
    create_accounts           INTEGER NOT NULL DEFAULT 0,
    new_accounts_all_libraries INTEGER NOT NULL DEFAULT 0
) STRICT;

-- An account is found by what the provider promises never to change or reuse: its issuer and
-- subject. Never by a username or an email address.
CREATE TABLE oidc_links (
    user_id    TEXT PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    issuer     TEXT NOT NULL,
    subject    TEXT NOT NULL,
    -- The name or address the provider gave, only to show which account is linked.
    shown_as   TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    UNIQUE (issuer, subject)
) STRICT;

-- What signed a session in, where removing it should end the session: a passkey or the
-- provider.
ALTER TABLE sessions ADD COLUMN signed_in_with TEXT;
