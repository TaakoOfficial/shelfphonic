-- Separate services that an administrator installed, what they may be given, and how the
-- latest request to each went. The address, which may hold a token, the signing secret and
-- the settings are sealed with secrets.key. See docs/decisions/0044-plugins.md.
CREATE TABLE plugins (
    id             TEXT PRIMARY KEY,
    -- The plugin's own name for itself, so that it is installed once.
    plugin_key     TEXT NOT NULL UNIQUE,
    address        BLOB NOT NULL,
    -- The description as last read, which approval is given to.
    manifest       TEXT NOT NULL,
    -- The permissions an administrator granted, or NULL until approved.
    approved       TEXT,
    enabled        INTEGER NOT NULL,
    secret         BLOB,
    settings       BLOB,
    created_at     INTEGER NOT NULL,
    last_run_at    INTEGER,
    last_at        INTEGER,
    last_operation TEXT,
    last_ok        INTEGER,
    last_error     TEXT
) STRICT;
