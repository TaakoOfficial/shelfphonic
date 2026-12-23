-- A library's folder may be a folder in an S3 bucket. The table itself is not rebuilt,
-- because editions and files point at it and would be deleted with the old one.
ALTER TABLE storage_locations DROP COLUMN provider;
ALTER TABLE storage_locations
    ADD COLUMN provider TEXT NOT NULL DEFAULT 'local' CHECK (provider IN ('local', 's3'));

CREATE TABLE s3_locations (
    location_id TEXT PRIMARY KEY REFERENCES storage_locations (id) ON DELETE CASCADE,
    endpoint    TEXT NOT NULL,
    region      TEXT NOT NULL,
    bucket      TEXT NOT NULL,
    prefix      TEXT NOT NULL,
    -- The access and secret key, encrypted with the key in secrets.key.
    credentials BLOB NOT NULL
) STRICT;
