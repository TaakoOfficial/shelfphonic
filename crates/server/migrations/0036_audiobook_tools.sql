-- Work that makes new files from an audiobook, or reads all of it. Kept apart from scans:
-- a job here belongs to an edition.
CREATE TABLE audio_jobs (
    id           TEXT PRIMARY KEY,
    edition_id   TEXT NOT NULL REFERENCES editions (id) ON DELETE CASCADE,
    kind         TEXT NOT NULL
                 CHECK (kind IN ('combine', 'embed', 'check', 'restore_chapters', 'restore_tracks')),
    options      TEXT NOT NULL DEFAULT '{}',
    state        TEXT NOT NULL
                 CHECK (state IN ('queued', 'running', 'completed', 'failed', 'cancelled')),
    -- Thousandths.
    progress     INTEGER NOT NULL DEFAULT 0,
    error        TEXT,
    -- The files made, as JSON. Paths are below the output folder.
    outputs      TEXT NOT NULL DEFAULT '[]',
    requested_by TEXT,
    created_at   INTEGER NOT NULL,
    started_at   INTEGER,
    finished_at  INTEGER
) STRICT;
CREATE INDEX audio_jobs_by_edition ON audio_jobs (edition_id, created_at);
CREATE UNIQUE INDEX audio_jobs_one_unfinished_per_edition ON audio_jobs (edition_id)
    WHERE state IN ('queued', 'running');

-- What reading a whole file found. It counts only while the file's fingerprint is the same.
CREATE TABLE audio_checks (
    file_id     TEXT PRIMARY KEY,
    edition_id  TEXT NOT NULL REFERENCES editions (id) ON DELETE CASCADE,
    fingerprint TEXT NOT NULL,
    -- Of every byte, unlike the fingerprint, which samples.
    hash        TEXT,
    error       TEXT,
    checked_at  INTEGER NOT NULL
) STRICT;
CREATE INDEX audio_checks_by_hash ON audio_checks (hash);
