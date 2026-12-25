-- What whoever hosts this server has set for it: limits, suspension and branding. Only the
-- management API writes here. See docs/decisions/0043-hosting-management.md.
CREATE TABLE instance (
    id                     INTEGER PRIMARY KEY CHECK (id = 1),
    -- Each limit is absent when there is none.
    max_users              INTEGER CHECK (max_users >= 1),
    max_libraries          INTEGER CHECK (max_libraries >= 0),
    max_storage_bytes      INTEGER CHECK (max_storage_bytes >= 0),
    monthly_transfer_bytes INTEGER CHECK (monthly_transfer_bytes >= 0),
    max_bytes_per_second   INTEGER CHECK (max_bytes_per_second >= 1024),
    max_conversions        INTEGER CHECK (max_conversions >= 0),
    suspended_at           INTEGER,
    suspension_message     TEXT,
    name                   TEXT,
    accent_color           TEXT,
    support_url            TEXT,
    logo                   BLOB,
    logo_hash              TEXT
) STRICT;
INSERT INTO instance (id) VALUES (1);

-- Bytes sent in each calendar month (UTC), for a monthly transfer limit.
CREATE TABLE instance_transfer (
    month TEXT PRIMARY KEY,
    bytes INTEGER NOT NULL
) STRICT, WITHOUT ROWID;

-- Folders the server put books in, counted towards a storage limit even after the library
-- that held them is removed.
CREATE TABLE added_folders (
    path TEXT PRIMARY KEY
) STRICT;
