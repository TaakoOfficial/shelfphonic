-- A library's folder may also be one on a WebDAV server. The list of kinds is changed by
-- replacing the column, as the table itself is not rebuilt; see 0005.
ALTER TABLE storage_locations
    ADD COLUMN kind TEXT NOT NULL DEFAULT 'local' CHECK (kind IN ('local', 's3', 'webdav'));
UPDATE storage_locations SET kind = provider;
ALTER TABLE storage_locations DROP COLUMN provider;
ALTER TABLE storage_locations RENAME COLUMN kind TO provider;

CREATE TABLE webdav_locations (
    location_id TEXT PRIMARY KEY REFERENCES storage_locations (id) ON DELETE CASCADE,
    address     TEXT NOT NULL,
    -- The user name and password, encrypted with the key in secrets.key.
    credentials BLOB NOT NULL
) STRICT;
