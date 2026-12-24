-- What the Calibre record beside an edition looked like when it was read, so that a change
-- made in Calibre, which need not touch the book's files, is noticed.
ALTER TABLE editions ADD COLUMN sidecar TEXT;

-- Outside services that an administrator has allowed to be asked about books. None until then.
CREATE TABLE metadata_providers (
    id      TEXT PRIMARY KEY,
    enabled INTEGER NOT NULL DEFAULT 0
) STRICT, WITHOUT ROWID;
