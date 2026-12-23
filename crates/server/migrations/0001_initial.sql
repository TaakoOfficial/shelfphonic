CREATE TABLE users (
    id                  TEXT PRIMARY KEY,
    username            TEXT NOT NULL COLLATE NOCASE UNIQUE,
    password_hash       TEXT NOT NULL,
    role                TEXT NOT NULL CHECK (role IN ('admin', 'user')),
    is_active           INTEGER NOT NULL DEFAULT 1,
    can_download        INTEGER NOT NULL DEFAULT 1,
    can_edit            INTEGER NOT NULL DEFAULT 0,
    all_libraries       INTEGER NOT NULL DEFAULT 1,
    created_at          INTEGER NOT NULL,
    updated_at          INTEGER NOT NULL
) STRICT;

CREATE TABLE sessions (
    id                    TEXT PRIMARY KEY,
    user_id               TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    refresh_hash          TEXT NOT NULL UNIQUE,
    previous_refresh_hash TEXT,
    client_name           TEXT NOT NULL,
    ip                    TEXT NOT NULL,
    created_at            INTEGER NOT NULL,
    rotated_at            INTEGER NOT NULL,
    last_used_at          INTEGER NOT NULL,
    expires_at            INTEGER NOT NULL,
    revoked_at            INTEGER
) STRICT;
CREATE INDEX sessions_by_user ON sessions (user_id);
CREATE INDEX sessions_by_previous ON sessions (previous_refresh_hash);

CREATE TABLE audit_log (
    id            TEXT PRIMARY KEY,
    at            INTEGER NOT NULL,
    actor_id      TEXT,            -- no foreign key: entries outlive accounts
    actor_name    TEXT,
    action        TEXT NOT NULL,
    target        TEXT,
    ip            TEXT
) STRICT;
CREATE INDEX audit_log_by_time ON audit_log (at);

CREATE TABLE libraries (
    id                    TEXT PRIMARY KEY,
    name                  TEXT NOT NULL COLLATE NOCASE UNIQUE,
    scan_interval_minutes INTEGER CHECK (scan_interval_minutes >= 5),
    last_scan_at          INTEGER,
    created_at            INTEGER NOT NULL,
    updated_at            INTEGER NOT NULL
) STRICT;

CREATE TABLE user_libraries (
    user_id    TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    library_id TEXT NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
    PRIMARY KEY (user_id, library_id)
) STRICT, WITHOUT ROWID;

CREATE TABLE storage_locations (
    id         TEXT PRIMARY KEY,
    library_id TEXT NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
    provider   TEXT NOT NULL CHECK (provider IN ('local')),
    path       TEXT NOT NULL,
    status     TEXT NOT NULL DEFAULT 'unknown' CHECK (status IN ('unknown', 'online', 'offline')),
    last_error TEXT,
    checked_at INTEGER,
    created_at INTEGER NOT NULL,
    UNIQUE (library_id, path)
) STRICT;

-- `seq` is the full-text rowid. It is explicit because VACUUM, which backups use, may
-- renumber implicit rowids.
CREATE TABLE works (
    seq            INTEGER PRIMARY KEY,
    id             TEXT NOT NULL UNIQUE,
    library_id     TEXT NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
    title          TEXT NOT NULL,
    sort_title     TEXT NOT NULL COLLATE NOCASE,
    author_sort    TEXT NOT NULL DEFAULT '' COLLATE NOCASE,
    subtitle       TEXT,
    description    TEXT,
    published_year INTEGER,
    cover_hash     TEXT,
    cover_width    INTEGER,
    cover_height   INTEGER,
    locked_fields  TEXT NOT NULL DEFAULT '[]',
    created_at     INTEGER NOT NULL,
    updated_at     INTEGER NOT NULL
) STRICT;
CREATE INDEX works_by_title ON works (library_id, sort_title, id);
CREATE INDEX works_by_author ON works (library_id, author_sort, sort_title, id);
CREATE INDEX works_by_added ON works (library_id, created_at, id);
CREATE INDEX works_all_by_title ON works (sort_title, id);
CREATE INDEX works_all_by_author ON works (author_sort, sort_title, id);
CREATE INDEX works_all_by_added ON works (created_at, id);

CREATE TABLE editions (
    id             TEXT PRIMARY KEY,
    work_id        TEXT NOT NULL REFERENCES works (id) ON DELETE CASCADE,
    location_id    TEXT NOT NULL REFERENCES storage_locations (id) ON DELETE CASCADE,
    root_path      TEXT NOT NULL,
    kind           TEXT NOT NULL CHECK (kind IN ('audiobook', 'ebook')),
    publisher      TEXT,
    published_year INTEGER,
    language       TEXT,
    isbn           TEXT,
    asin           TEXT,
    duration_ms    INTEGER,
    size           INTEGER NOT NULL,
    fingerprint    TEXT NOT NULL,
    status         TEXT NOT NULL DEFAULT 'present' CHECK (status IN ('present', 'missing')),
    missing_since  INTEGER,
    -- Set when a person chose this edition's work, so scans leave it there.
    work_pinned    INTEGER NOT NULL DEFAULT 0,
    locked_fields  TEXT NOT NULL DEFAULT '[]',
    created_at     INTEGER NOT NULL,
    updated_at     INTEGER NOT NULL,
    UNIQUE (location_id, root_path)
) STRICT;
CREATE INDEX editions_by_work ON editions (work_id, kind);
CREATE INDEX editions_by_fingerprint ON editions (fingerprint);

CREATE TABLE media_files (
    id          TEXT PRIMARY KEY,
    edition_id  TEXT NOT NULL REFERENCES editions (id) ON DELETE CASCADE,
    location_id TEXT NOT NULL REFERENCES storage_locations (id) ON DELETE CASCADE,
    path        TEXT NOT NULL,
    position    INTEGER NOT NULL,
    format      TEXT NOT NULL,
    size        INTEGER NOT NULL,
    modified_ms INTEGER NOT NULL,
    fingerprint TEXT NOT NULL,
    duration_ms INTEGER,
    bitrate     INTEGER,
    codec       TEXT,
    channels    INTEGER,
    sample_rate INTEGER,
    error       TEXT,
    created_at  INTEGER NOT NULL,
    UNIQUE (location_id, path)
) STRICT;
CREATE INDEX media_files_by_edition ON media_files (edition_id, position);
CREATE INDEX media_files_with_errors ON media_files (edition_id) WHERE error IS NOT NULL;

CREATE TABLE chapters (
    edition_id TEXT NOT NULL REFERENCES editions (id) ON DELETE CASCADE,
    position   INTEGER NOT NULL,
    start_ms   INTEGER NOT NULL,
    end_ms     INTEGER NOT NULL,
    title      TEXT NOT NULL,
    PRIMARY KEY (edition_id, position)
) STRICT, WITHOUT ROWID;

CREATE TABLE people (
    id        TEXT PRIMARY KEY,
    name      TEXT NOT NULL,
    sort_name TEXT NOT NULL COLLATE NOCASE,
    name_key  TEXT NOT NULL UNIQUE
) STRICT;

CREATE TABLE work_authors (
    work_id   TEXT NOT NULL REFERENCES works (id) ON DELETE CASCADE,
    person_id TEXT NOT NULL REFERENCES people (id),
    position  INTEGER NOT NULL,
    PRIMARY KEY (work_id, person_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX work_authors_by_person ON work_authors (person_id, work_id);

CREATE TABLE edition_narrators (
    edition_id TEXT NOT NULL REFERENCES editions (id) ON DELETE CASCADE,
    person_id  TEXT NOT NULL REFERENCES people (id),
    position   INTEGER NOT NULL,
    PRIMARY KEY (edition_id, person_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX edition_narrators_by_person ON edition_narrators (person_id, edition_id);

CREATE TABLE series (
    id         TEXT PRIMARY KEY,
    library_id TEXT NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
    name       TEXT NOT NULL,
    sort_name  TEXT NOT NULL COLLATE NOCASE,
    name_key   TEXT NOT NULL,
    UNIQUE (library_id, name_key)
) STRICT;

CREATE TABLE work_series (
    work_id       TEXT NOT NULL REFERENCES works (id) ON DELETE CASCADE,
    series_id     TEXT NOT NULL REFERENCES series (id) ON DELETE CASCADE,
    sequence      TEXT,
    sequence_sort REAL,
    PRIMARY KEY (work_id, series_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX work_series_by_series ON work_series (series_id, sequence_sort);

CREATE TABLE genres (
    id       TEXT PRIMARY KEY,
    name     TEXT NOT NULL,
    name_key TEXT NOT NULL UNIQUE
) STRICT;

CREATE TABLE work_genres (
    work_id  TEXT NOT NULL REFERENCES works (id) ON DELETE CASCADE,
    genre_id TEXT NOT NULL REFERENCES genres (id),
    PRIMARY KEY (work_id, genre_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX work_genres_by_genre ON work_genres (genre_id, work_id);

CREATE VIRTUAL TABLE works_fts USING fts5 (
    title, people, series, other,
    tokenize = 'unicode61 remove_diacritics 2',
    prefix = '2 3'
);
CREATE TRIGGER works_fts_delete AFTER DELETE ON works BEGIN
    DELETE FROM works_fts WHERE rowid = old.seq;
END;

CREATE TABLE jobs (
    id           TEXT PRIMARY KEY,
    kind         TEXT NOT NULL CHECK (kind IN ('scan')),
    library_id   TEXT NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
    full         INTEGER NOT NULL DEFAULT 0,
    allow_empty  INTEGER NOT NULL DEFAULT 0,
    state        TEXT NOT NULL
                 CHECK (state IN ('queued', 'running', 'paused', 'completed', 'failed', 'cancelled')),
    progress     TEXT NOT NULL DEFAULT '{}',
    error        TEXT,
    requested_by TEXT,
    created_at   INTEGER NOT NULL,
    started_at   INTEGER,
    finished_at  INTEGER
) STRICT;
CREATE INDEX jobs_by_time ON jobs (created_at);
CREATE UNIQUE INDEX jobs_one_unfinished_per_library ON jobs (library_id)
    WHERE state IN ('queued', 'running', 'paused');
