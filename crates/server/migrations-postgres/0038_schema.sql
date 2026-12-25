-- The schema of migrations 0001 to 0038 of the SQLite database, for PostgreSQL. Later
-- changes are migrations here and there with the same number.
--
-- Text compares byte by byte, as SQLite's does. Columns SQLite declares NOCASE use a
-- collation that ignores case.

CREATE COLLATION nocase (provider = icu, locale = 'und-u-ks-level2', deterministic = false);

-- Functions of SQLite that the queries use.

CREATE FUNCTION unixepoch(modifier text) RETURNS double precision
LANGUAGE sql STABLE AS $$ SELECT CAST(extract(epoch FROM statement_timestamp()) AS double precision) $$;

CREATE FUNCTION instr(haystack text, needle text) RETURNS bigint
LANGUAGE sql IMMUTABLE STRICT AS $$ SELECT CAST(strpos(haystack COLLATE "C", needle) AS bigint) $$;

CREATE FUNCTION json_each(list text) RETURNS TABLE (key bigint, value text)
LANGUAGE sql IMMUTABLE STRICT AS $$
    SELECT ordinality - 1, element FROM json_array_elements_text(CAST(list AS json)) WITH ORDINALITY AS t (element, ordinality)
$$;

CREATE FUNCTION json_array_of(list text[]) RETURNS json
LANGUAGE sql IMMUTABLE STRICT AS $$ SELECT array_to_json(list) $$;

CREATE AGGREGATE json_group_array(text) (
    SFUNC = array_append, STYPE = text[], INITCOND = '{}', FINALFUNC = json_array_of
);

-- SQLite's max and min of two values.
CREATE FUNCTION max(bigint, bigint) RETURNS bigint
LANGUAGE sql IMMUTABLE STRICT AS $$ SELECT GREATEST($1, $2) $$;

CREATE FUNCTION min(bigint, bigint) RETURNS bigint
LANGUAGE sql IMMUTABLE STRICT AS $$ SELECT LEAST($1, $2) $$;

CREATE TABLE users (
    id                  TEXT COLLATE "C" PRIMARY KEY,
    username            TEXT NOT NULL COLLATE nocase UNIQUE,
    password_hash       TEXT COLLATE "C" NOT NULL,
    role                TEXT COLLATE "C" NOT NULL CHECK (role IN ('admin', 'user')),
    is_active           BOOLEAN NOT NULL DEFAULT TRUE,
    can_download        BOOLEAN NOT NULL DEFAULT TRUE,
    can_edit            BOOLEAN NOT NULL DEFAULT FALSE,
    all_libraries       BOOLEAN NOT NULL DEFAULT TRUE,
    created_at          BIGINT NOT NULL,
    updated_at          BIGINT NOT NULL,
    can_manage_podcasts BOOLEAN NOT NULL DEFAULT FALSE,
    can_add_books       BOOLEAN NOT NULL DEFAULT FALSE,
    expires_at          BIGINT,
    max_streams         BIGINT CHECK (max_streams IS NULL OR max_streams > 0),
    max_age_rating      BIGINT CHECK (max_age_rating IS NULL OR max_age_rating BETWEEN 0 AND 18),
    allow_unrated       BOOLEAN NOT NULL DEFAULT FALSE
);

CREATE VIEW usable_accounts AS
SELECT * FROM users
WHERE is_active
  AND (expires_at IS NULL OR expires_at > CAST(unixepoch('subsec') * 1000 AS BIGINT));

CREATE TABLE sessions (
    id                    TEXT COLLATE "C" PRIMARY KEY,
    user_id               TEXT COLLATE "C" NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    refresh_hash          TEXT COLLATE "C" NOT NULL UNIQUE,
    previous_refresh_hash TEXT COLLATE "C",
    client_name           TEXT COLLATE "C" NOT NULL,
    ip                    TEXT COLLATE "C" NOT NULL,
    created_at            BIGINT NOT NULL,
    rotated_at            BIGINT NOT NULL,
    last_used_at          BIGINT NOT NULL,
    expires_at            BIGINT NOT NULL,
    revoked_at            BIGINT,
    rotation_seen         BOOLEAN NOT NULL DEFAULT TRUE,
    signed_in_with        TEXT COLLATE "C"
);
CREATE INDEX sessions_by_user ON sessions (user_id);
CREATE INDEX sessions_by_previous ON sessions (previous_refresh_hash);

CREATE TABLE audit_log (
    id         TEXT COLLATE "C" PRIMARY KEY,
    at         BIGINT NOT NULL,
    actor_id   TEXT COLLATE "C", -- no foreign key: entries outlive accounts
    actor_name TEXT COLLATE "C",
    action     TEXT COLLATE "C" NOT NULL,
    target     TEXT COLLATE "C",
    ip         TEXT COLLATE "C"
);
CREATE INDEX audit_log_by_time ON audit_log (at);

CREATE TABLE libraries (
    id                    TEXT COLLATE "C" PRIMARY KEY,
    name                  TEXT NOT NULL COLLATE nocase UNIQUE,
    scan_interval_minutes BIGINT CHECK (scan_interval_minutes >= 5),
    last_scan_at          BIGINT,
    created_at            BIGINT NOT NULL,
    updated_at            BIGINT NOT NULL,
    added_books_folder    TEXT COLLATE "C"
);

CREATE TABLE user_libraries (
    user_id    TEXT COLLATE "C" NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    library_id TEXT COLLATE "C" NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
    PRIMARY KEY (user_id, library_id)
);

CREATE TABLE storage_locations (
    id         TEXT COLLATE "C" PRIMARY KEY,
    library_id TEXT COLLATE "C" NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
    path       TEXT COLLATE "C" NOT NULL,
    status     TEXT COLLATE "C" NOT NULL DEFAULT 'unknown' CHECK (status IN ('unknown', 'online', 'offline')),
    last_error TEXT COLLATE "C",
    checked_at BIGINT,
    created_at BIGINT NOT NULL,
    provider   TEXT COLLATE "C" NOT NULL DEFAULT 'local' CHECK (provider IN ('local', 's3', 'webdav')),
    UNIQUE (library_id, path)
);

CREATE TABLE s3_locations (
    location_id TEXT COLLATE "C" PRIMARY KEY REFERENCES storage_locations (id) ON DELETE CASCADE,
    endpoint    TEXT COLLATE "C" NOT NULL,
    region      TEXT COLLATE "C" NOT NULL,
    bucket      TEXT COLLATE "C" NOT NULL,
    prefix      TEXT COLLATE "C" NOT NULL,
    credentials BYTEA NOT NULL
);

CREATE TABLE webdav_locations (
    location_id TEXT COLLATE "C" PRIMARY KEY REFERENCES storage_locations (id) ON DELETE CASCADE,
    address     TEXT COLLATE "C" NOT NULL,
    credentials BYTEA NOT NULL
);

CREATE TABLE works (
    seq            BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,
    id             TEXT COLLATE "C" NOT NULL UNIQUE,
    library_id     TEXT COLLATE "C" NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
    title          TEXT COLLATE "C" NOT NULL,
    sort_title     TEXT NOT NULL COLLATE nocase,
    author_sort    TEXT NOT NULL DEFAULT '' COLLATE nocase,
    subtitle       TEXT COLLATE "C",
    description    TEXT COLLATE "C",
    published_year BIGINT,
    cover_hash     TEXT COLLATE "C",
    cover_width    BIGINT,
    cover_height   BIGINT,
    locked_fields  TEXT COLLATE "C" NOT NULL DEFAULT '[]',
    created_at     BIGINT NOT NULL,
    updated_at     BIGINT NOT NULL,
    age_rating     BIGINT CHECK (age_rating IS NULL OR age_rating BETWEEN 0 AND 18)
);
CREATE INDEX works_by_title ON works (library_id, sort_title, id);
CREATE INDEX works_by_author ON works (library_id, author_sort, sort_title, id);
CREATE INDEX works_by_added ON works (library_id, created_at, id, sort_title);
CREATE INDEX works_all_by_title ON works (sort_title, id);
CREATE INDEX works_all_by_author ON works (author_sort, sort_title, id);
CREATE INDEX works_all_by_added ON works (created_at, id);

CREATE TABLE editions (
    id             TEXT COLLATE "C" PRIMARY KEY,
    work_id        TEXT COLLATE "C" NOT NULL REFERENCES works (id) ON DELETE CASCADE,
    location_id    TEXT COLLATE "C" NOT NULL REFERENCES storage_locations (id) ON DELETE CASCADE,
    root_path      TEXT COLLATE "C" NOT NULL,
    kind           TEXT COLLATE "C" NOT NULL CHECK (kind IN ('audiobook', 'ebook')),
    publisher      TEXT COLLATE "C",
    published_year BIGINT,
    language       TEXT COLLATE "C",
    isbn           TEXT COLLATE "C",
    asin           TEXT COLLATE "C",
    duration_ms    BIGINT,
    size           BIGINT NOT NULL,
    fingerprint    TEXT COLLATE "C" NOT NULL,
    status         TEXT COLLATE "C" NOT NULL DEFAULT 'present' CHECK (status IN ('present', 'missing')),
    missing_since  BIGINT,
    work_pinned    BOOLEAN NOT NULL DEFAULT FALSE,
    locked_fields  TEXT COLLATE "C" NOT NULL DEFAULT '[]',
    created_at     BIGINT NOT NULL,
    updated_at     BIGINT NOT NULL,
    page_count     BIGINT,
    sidecar        TEXT COLLATE "C",
    UNIQUE (location_id, root_path)
);
CREATE INDEX editions_by_work ON editions (work_id, kind, id);
CREATE INDEX editions_by_fingerprint ON editions (fingerprint);

CREATE TABLE media_files (
    id          TEXT COLLATE "C" PRIMARY KEY,
    edition_id  TEXT COLLATE "C" NOT NULL REFERENCES editions (id) ON DELETE CASCADE,
    location_id TEXT COLLATE "C" NOT NULL REFERENCES storage_locations (id) ON DELETE CASCADE,
    path        TEXT COLLATE "C" NOT NULL,
    position    BIGINT NOT NULL,
    format      TEXT COLLATE "C" NOT NULL,
    size        BIGINT NOT NULL,
    modified_ms BIGINT NOT NULL,
    fingerprint TEXT COLLATE "C" NOT NULL,
    duration_ms BIGINT,
    bitrate     BIGINT,
    codec       TEXT COLLATE "C",
    channels    BIGINT,
    sample_rate BIGINT,
    error       TEXT COLLATE "C",
    created_at  BIGINT NOT NULL,
    UNIQUE (location_id, path)
);
CREATE INDEX media_files_by_edition ON media_files (edition_id, position);
CREATE INDEX media_files_with_errors ON media_files (edition_id) WHERE error IS NOT NULL;

CREATE TABLE chapters (
    edition_id TEXT COLLATE "C" NOT NULL REFERENCES editions (id) ON DELETE CASCADE,
    position   BIGINT NOT NULL,
    start_ms   BIGINT NOT NULL,
    end_ms     BIGINT NOT NULL,
    title      TEXT COLLATE "C" NOT NULL,
    PRIMARY KEY (edition_id, position)
);

CREATE TABLE people (
    id        TEXT COLLATE "C" PRIMARY KEY,
    name      TEXT COLLATE "C" NOT NULL,
    sort_name TEXT NOT NULL COLLATE nocase,
    name_key  TEXT COLLATE "C" NOT NULL UNIQUE
);

CREATE TABLE work_authors (
    work_id   TEXT COLLATE "C" NOT NULL REFERENCES works (id) ON DELETE CASCADE,
    person_id TEXT COLLATE "C" NOT NULL REFERENCES people (id),
    position  BIGINT NOT NULL,
    PRIMARY KEY (work_id, person_id)
);
CREATE INDEX work_authors_by_person ON work_authors (person_id, work_id);

CREATE TABLE edition_narrators (
    edition_id TEXT COLLATE "C" NOT NULL REFERENCES editions (id) ON DELETE CASCADE,
    person_id  TEXT COLLATE "C" NOT NULL REFERENCES people (id),
    position   BIGINT NOT NULL,
    PRIMARY KEY (edition_id, person_id)
);
CREATE INDEX edition_narrators_by_person ON edition_narrators (person_id, edition_id);

CREATE TABLE series (
    id         TEXT COLLATE "C" PRIMARY KEY,
    library_id TEXT COLLATE "C" NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
    name       TEXT COLLATE "C" NOT NULL,
    sort_name  TEXT NOT NULL COLLATE nocase,
    name_key   TEXT COLLATE "C" NOT NULL,
    UNIQUE (library_id, name_key)
);

CREATE TABLE work_series (
    work_id       TEXT COLLATE "C" NOT NULL REFERENCES works (id) ON DELETE CASCADE,
    series_id     TEXT COLLATE "C" NOT NULL REFERENCES series (id) ON DELETE CASCADE,
    sequence      TEXT COLLATE "C",
    sequence_sort DOUBLE PRECISION,
    PRIMARY KEY (work_id, series_id)
);
CREATE INDEX work_series_by_series ON work_series (series_id, sequence_sort);

CREATE TABLE genres (
    id       TEXT COLLATE "C" PRIMARY KEY,
    name     TEXT COLLATE "C" NOT NULL,
    name_key TEXT COLLATE "C" NOT NULL UNIQUE
);

CREATE TABLE work_genres (
    work_id  TEXT COLLATE "C" NOT NULL REFERENCES works (id) ON DELETE CASCADE,
    genre_id TEXT COLLATE "C" NOT NULL REFERENCES genres (id),
    PRIMARY KEY (work_id, genre_id)
);
CREATE INDEX work_genres_by_genre ON work_genres (genre_id, work_id);

-- Full-text search. The server splits text into words itself, so that both databases
-- find the same ones.
CREATE TABLE works_fts (
    rowid BIGINT PRIMARY KEY REFERENCES works (seq) ON DELETE CASCADE,
    doc   TSVECTOR NOT NULL
);
CREATE INDEX works_fts_by_word ON works_fts USING gin (doc);

-- Every word in the index and how many works have it, as SQLite's fts5vocab says.
CREATE TABLE works_terms (
    term TEXT COLLATE "C" PRIMARY KEY,
    doc  BIGINT NOT NULL
);

CREATE FUNCTION count_terms() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'INSERT' THEN
        INSERT INTO works_terms (term, doc)
        SELECT word, 1 FROM unnest(tsvector_to_array(NEW.doc)) AS word
        ON CONFLICT (term) DO UPDATE SET doc = works_terms.doc + 1;
    ELSE
        UPDATE works_terms SET doc = doc - 1 WHERE term = ANY (tsvector_to_array(OLD.doc));
        DELETE FROM works_terms WHERE term = ANY (tsvector_to_array(OLD.doc)) AND doc <= 0;
    END IF;
    RETURN NULL;
END
$$;

CREATE TRIGGER works_terms_counted AFTER INSERT OR DELETE ON works_fts
FOR EACH ROW EXECUTE FUNCTION count_terms();

CREATE TABLE jobs (
    id           TEXT COLLATE "C" PRIMARY KEY,
    kind         TEXT COLLATE "C" NOT NULL CHECK (kind IN ('scan')),
    library_id   TEXT COLLATE "C" NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
    "full"       BOOLEAN NOT NULL DEFAULT FALSE,
    allow_empty  BOOLEAN NOT NULL DEFAULT FALSE,
    state        TEXT COLLATE "C" NOT NULL
                 CHECK (state IN ('queued', 'running', 'paused', 'completed', 'failed', 'cancelled')),
    progress     TEXT COLLATE "C" NOT NULL DEFAULT '{}',
    error        TEXT COLLATE "C",
    requested_by TEXT COLLATE "C",
    created_at   BIGINT NOT NULL,
    started_at   BIGINT,
    finished_at  BIGINT
);
CREATE INDEX jobs_by_time ON jobs (created_at);
CREATE UNIQUE INDEX jobs_one_unfinished_per_library ON jobs (library_id)
    WHERE state IN ('queued', 'running', 'paused');

CREATE TABLE progress (
    user_id     TEXT COLLATE "C" NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    edition_id  TEXT COLLATE "C" NOT NULL REFERENCES editions (id) ON DELETE CASCADE,
    position_ms BIGINT NOT NULL CHECK (position_ms >= 0),
    finished    BOOLEAN NOT NULL,
    updated_at  BIGINT NOT NULL,
    started_at  BIGINT NOT NULL DEFAULT 0,
    finished_at BIGINT,
    PRIMARY KEY (user_id, edition_id)
);
CREATE INDEX progress_by_edition ON progress (edition_id);

CREATE TABLE listening_sessions (
    id              TEXT COLLATE "C" PRIMARY KEY,
    user_id         TEXT COLLATE "C" NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    edition_id      TEXT COLLATE "C" NOT NULL REFERENCES editions (id) ON DELETE CASCADE,
    auth_session_id TEXT COLLATE "C" REFERENCES sessions (id) ON DELETE SET NULL,
    device          TEXT COLLATE "C" NOT NULL, -- JSON, as the app described itself
    player          TEXT COLLATE "C" NOT NULL,
    day             TEXT COLLATE "C" NOT NULL,
    start_ms        BIGINT NOT NULL,
    position_ms     BIGINT NOT NULL,
    listened_ms     BIGINT NOT NULL,
    started_at      BIGINT NOT NULL,
    updated_at      BIGINT NOT NULL,
    closed_at       BIGINT
);
CREATE INDEX listening_sessions_by_user ON listening_sessions (user_id, updated_at);
CREATE INDEX listening_sessions_by_edition ON listening_sessions (edition_id);
CREATE INDEX listening_sessions_by_sign_in ON listening_sessions (auth_session_id);

CREATE TABLE bookmarks (
    user_id    TEXT COLLATE "C" NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    edition_id TEXT COLLATE "C" NOT NULL REFERENCES editions (id) ON DELETE CASCADE,
    seconds    BIGINT NOT NULL CHECK (seconds >= 0),
    title      TEXT COLLATE "C" NOT NULL,
    created_at BIGINT NOT NULL,
    PRIMARY KEY (user_id, edition_id, seconds)
);
CREATE INDEX bookmarks_by_edition ON bookmarks (edition_id);

CREATE TABLE lists (
    id          TEXT COLLATE "C" PRIMARY KEY,
    library_id  TEXT COLLATE "C" NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
    owner_id    TEXT COLLATE "C" REFERENCES users (id) ON DELETE CASCADE,
    name        TEXT COLLATE "C" NOT NULL,
    description TEXT COLLATE "C",
    created_at  BIGINT NOT NULL,
    updated_at  BIGINT NOT NULL
);
CREATE INDEX lists_by_library ON lists (library_id, owner_id);
CREATE INDEX lists_by_owner ON lists (owner_id);

CREATE TABLE list_items (
    list_id    TEXT COLLATE "C" NOT NULL REFERENCES lists (id) ON DELETE CASCADE,
    edition_id TEXT COLLATE "C" NOT NULL REFERENCES editions (id) ON DELETE CASCADE,
    position   BIGINT NOT NULL,
    PRIMARY KEY (list_id, edition_id)
);
CREATE INDEX list_items_by_edition ON list_items (edition_id);

CREATE TABLE reading (
    user_id      TEXT COLLATE "C" NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    edition_id   TEXT COLLATE "C" NOT NULL REFERENCES editions (id) ON DELETE CASCADE,
    location     TEXT COLLATE "C" NOT NULL,
    fraction     DOUBLE PRECISION NOT NULL CHECK (fraction >= 0 AND fraction <= 1),
    finished     BOOLEAN NOT NULL,
    updated_at   BIGINT NOT NULL,
    started_at   BIGINT NOT NULL,
    finished_at  BIGINT,
    app_location TEXT COLLATE "C",
    PRIMARY KEY (user_id, edition_id)
);
CREATE INDEX reading_by_edition ON reading (edition_id);

CREATE VIEW activity AS
    SELECT user_id, edition_id, finished, updated_at FROM progress WHERE position_ms > 0 OR finished
    UNION ALL
    SELECT user_id, edition_id, finished, updated_at FROM reading WHERE fraction > 0 OR finished;

CREATE TABLE totp (
    user_id      TEXT COLLATE "C" PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    secret       BYTEA NOT NULL,
    confirmed_at BIGINT,
    last_step    BIGINT NOT NULL DEFAULT 0,
    failed_codes BIGINT NOT NULL DEFAULT 0,
    locked_until BIGINT NOT NULL DEFAULT 0,
    created_at   BIGINT NOT NULL
);

CREATE TABLE recovery_codes (
    user_id   TEXT COLLATE "C" NOT NULL REFERENCES totp (user_id) ON DELETE CASCADE,
    code_hash TEXT COLLATE "C" NOT NULL,
    PRIMARY KEY (user_id, code_hash)
);

CREATE TABLE app_passwords (
    id           TEXT COLLATE "C" PRIMARY KEY,
    user_id      TEXT COLLATE "C" NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    name         TEXT COLLATE "C" NOT NULL,
    hash         TEXT COLLATE "C" NOT NULL UNIQUE,
    created_at   BIGINT NOT NULL,
    last_used_at BIGINT,
    purpose      TEXT COLLATE "C" NOT NULL DEFAULT 'opds' CHECK (purpose IN ('opds', 'koreader'))
);
CREATE INDEX app_passwords_by_user ON app_passwords (user_id);

CREATE TABLE podcasts (
    id            TEXT COLLATE "C" PRIMARY KEY,
    feed_url      TEXT COLLATE "C" NOT NULL UNIQUE,
    title         TEXT COLLATE "C" NOT NULL,
    author        TEXT COLLATE "C" NOT NULL DEFAULT '',
    description   TEXT COLLATE "C" NOT NULL DEFAULT '[]', -- JSON, show notes reduced to text and links
    site_url      TEXT COLLATE "C",
    artwork_url   TEXT COLLATE "C",
    cover_hash    TEXT COLLATE "C",
    cover_width   BIGINT,
    cover_height  BIGINT,
    auto_download BOOLEAN NOT NULL DEFAULT FALSE,
    keep          BIGINT NOT NULL DEFAULT 0 CHECK (keep >= 0),
    etag          TEXT COLLATE "C",
    last_modified TEXT COLLATE "C",
    checked_at    BIGINT,
    refreshed_at  BIGINT,
    last_error    TEXT COLLATE "C",
    created_at    BIGINT NOT NULL
);

CREATE TABLE episodes (
    id             TEXT COLLATE "C" PRIMARY KEY,
    podcast_id     TEXT COLLATE "C" NOT NULL REFERENCES podcasts (id) ON DELETE CASCADE,
    guid           TEXT COLLATE "C" NOT NULL,
    title          TEXT COLLATE "C" NOT NULL,
    notes          TEXT COLLATE "C" NOT NULL, -- JSON, as the description of a podcast
    audio_url      TEXT COLLATE "C" NOT NULL,
    audio_type     TEXT COLLATE "C" NOT NULL,
    size           BIGINT, -- as the feed says
    duration_ms    BIGINT, -- as the feed says
    published_at   BIGINT NOT NULL,
    season         BIGINT,
    number         BIGINT,
    download       TEXT COLLATE "C" NOT NULL DEFAULT 'none'
                   CHECK (download IN ('none', 'queued', 'downloading', 'done', 'failed')),
    download_auto  BOOLEAN NOT NULL DEFAULT FALSE,
    download_error TEXT COLLATE "C",
    file_size      BIGINT,
    queued_at      BIGINT,
    created_at     BIGINT NOT NULL,
    UNIQUE (podcast_id, guid)
);
CREATE INDEX episodes_by_date ON episodes (podcast_id, published_at DESC, id);
CREATE INDEX episodes_waiting ON episodes (download, queued_at) WHERE download <> 'none';

CREATE TABLE episode_progress (
    user_id     TEXT COLLATE "C" NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    episode_id  TEXT COLLATE "C" NOT NULL REFERENCES episodes (id) ON DELETE CASCADE,
    position_ms BIGINT NOT NULL CHECK (position_ms >= 0),
    finished    BOOLEAN NOT NULL,
    duration_ms BIGINT,
    updated_at  BIGINT NOT NULL,
    started_at  BIGINT NOT NULL,
    finished_at BIGINT,
    PRIMARY KEY (user_id, episode_id)
);
CREATE INDEX episode_progress_by_episode ON episode_progress (episode_id);
CREATE INDEX episode_progress_by_time ON episode_progress (user_id, updated_at);

CREATE TABLE episode_sessions (
    id              TEXT COLLATE "C" PRIMARY KEY,
    user_id         TEXT COLLATE "C" NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    episode_id      TEXT COLLATE "C" NOT NULL REFERENCES episodes (id) ON DELETE CASCADE,
    device          TEXT COLLATE "C" NOT NULL,
    day             TEXT COLLATE "C" NOT NULL,
    start_ms        BIGINT NOT NULL,
    position_ms     BIGINT NOT NULL,
    listened_ms     BIGINT NOT NULL,
    started_at      BIGINT NOT NULL,
    updated_at      BIGINT NOT NULL,
    auth_session_id TEXT COLLATE "C" REFERENCES sessions (id) ON DELETE SET NULL,
    player          TEXT COLLATE "C" NOT NULL DEFAULT '',
    closed_at       BIGINT
);
CREATE INDEX episode_sessions_by_user ON episode_sessions (user_id, updated_at);
CREATE INDEX episode_sessions_by_episode ON episode_sessions (episode_id);
CREATE INDEX episode_sessions_by_sign_in ON episode_sessions (auth_session_id);

CREATE TABLE smart_collections (
    id          TEXT COLLATE "C" PRIMARY KEY,
    library_id  TEXT COLLATE "C" NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
    owner_id    TEXT COLLATE "C" REFERENCES users (id) ON DELETE CASCADE,
    name        TEXT COLLATE "C" NOT NULL,
    description TEXT COLLATE "C",
    rules       TEXT COLLATE "C" NOT NULL,
    created_at  BIGINT NOT NULL,
    updated_at  BIGINT NOT NULL
);
CREATE INDEX smart_collections_by_library ON smart_collections (library_id, owner_id);
CREATE INDEX smart_collections_by_owner ON smart_collections (owner_id);

CREATE TABLE metadata_providers (
    id      TEXT COLLATE "C" PRIMARY KEY,
    enabled BOOLEAN NOT NULL DEFAULT FALSE
);

CREATE TABLE passkeys (
    id            TEXT COLLATE "C" PRIMARY KEY,
    user_id       TEXT COLLATE "C" NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    name          TEXT COLLATE "C" NOT NULL,
    credential_id BYTEA NOT NULL UNIQUE,
    credential    TEXT COLLATE "C" NOT NULL,
    created_at    BIGINT NOT NULL,
    last_used_at  BIGINT
);
CREATE INDEX passkeys_by_user ON passkeys (user_id);

CREATE TABLE oidc_provider (
    id                         BIGINT PRIMARY KEY CHECK (id = 1),
    enabled                    BOOLEAN NOT NULL,
    issuer                     TEXT COLLATE "C" NOT NULL,
    client_id                  TEXT COLLATE "C" NOT NULL,
    client_secret              BYTEA,
    label                      TEXT COLLATE "C" NOT NULL,
    create_accounts            BOOLEAN NOT NULL DEFAULT FALSE,
    new_accounts_all_libraries BOOLEAN NOT NULL DEFAULT FALSE
);

CREATE TABLE oidc_links (
    user_id    TEXT COLLATE "C" PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    issuer     TEXT COLLATE "C" NOT NULL,
    subject    TEXT COLLATE "C" NOT NULL,
    shown_as   TEXT COLLATE "C" NOT NULL,
    created_at BIGINT NOT NULL,
    UNIQUE (issuer, subject)
);

CREATE TABLE content_providers (
    id      TEXT COLLATE "C" PRIMARY KEY,
    enabled BOOLEAN NOT NULL DEFAULT FALSE
);

CREATE TABLE content_downloads (
    id           TEXT COLLATE "C" PRIMARY KEY,
    provider     TEXT COLLATE "C" NOT NULL,
    item_id      TEXT COLLATE "C" NOT NULL,
    title        TEXT COLLATE "C" NOT NULL,
    authors      TEXT COLLATE "C" NOT NULL,
    library_id   TEXT COLLATE "C" NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
    requested_by TEXT COLLATE "C" REFERENCES users (id) ON DELETE SET NULL,
    state        TEXT COLLATE "C" NOT NULL DEFAULT 'queued'
                 CHECK (state IN ('queued', 'downloading', 'done', 'failed', 'cancelled')),
    error        TEXT COLLATE "C",
    folder       TEXT COLLATE "C",
    bytes        BIGINT NOT NULL DEFAULT 0,
    files_done   BIGINT NOT NULL DEFAULT 0,
    files_total  BIGINT NOT NULL DEFAULT 0,
    hidden       BOOLEAN NOT NULL DEFAULT FALSE,
    created_at   BIGINT NOT NULL,
    started_at   BIGINT,
    finished_at  BIGINT
);
CREATE INDEX content_downloads_by_date ON content_downloads (created_at);
CREATE UNIQUE INDEX content_downloads_active ON content_downloads (provider, item_id, library_id)
    WHERE state IN ('queued', 'downloading');

CREATE TABLE koreader_places (
    user_id    TEXT COLLATE "C" NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    document   TEXT COLLATE "C" NOT NULL,
    device_id  TEXT COLLATE "C" NOT NULL,
    device     TEXT COLLATE "C" NOT NULL,
    progress   TEXT COLLATE "C" NOT NULL,
    percentage DOUBLE PRECISION NOT NULL CHECK (percentage >= 0 AND percentage <= 1),
    updated_at BIGINT NOT NULL,
    forgotten  BOOLEAN NOT NULL DEFAULT FALSE,
    PRIMARY KEY (user_id, document, device_id)
);
CREATE INDEX koreader_places_by_age ON koreader_places (user_id, updated_at);
CREATE INDEX koreader_places_by_document ON koreader_places (document);

CREATE TABLE koreader_files (
    file_id     TEXT COLLATE "C" PRIMARY KEY REFERENCES media_files (id) ON DELETE CASCADE,
    size        BIGINT NOT NULL,
    modified_ms BIGINT NOT NULL,
    content     TEXT COLLATE "C" NOT NULL,
    name        TEXT COLLATE "C" NOT NULL
);
CREATE INDEX koreader_files_by_content ON koreader_files (content);
CREATE INDEX koreader_files_by_name ON koreader_files (name);

CREATE TABLE book_requests (
    id         TEXT COLLATE "C" PRIMARY KEY,
    user_id    TEXT COLLATE "C" NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    title      TEXT COLLATE "C" NOT NULL,
    author     TEXT COLLATE "C" NOT NULL,
    kind       TEXT COLLATE "C" NOT NULL CHECK (kind IN ('audiobook', 'ebook')),
    note       TEXT COLLATE "C",
    state      TEXT COLLATE "C" NOT NULL DEFAULT 'open' CHECK (state IN ('open', 'declined', 'fulfilled')),
    reason     TEXT COLLATE "C",
    work_id    TEXT COLLATE "C" REFERENCES works (id) ON DELETE SET NULL,
    created_at BIGINT NOT NULL,
    closed_at  BIGINT,
    seen_at    BIGINT
);
CREATE INDEX book_requests_by_person ON book_requests (user_id, state);
CREATE INDEX book_requests_by_state ON book_requests (state, created_at);
CREATE INDEX book_requests_by_work ON book_requests (work_id);
CREATE UNIQUE INDEX book_requests_open ON book_requests (user_id, kind, lower(title), lower(author))
    WHERE state = 'open';

CREATE TABLE match_runs (
    id              TEXT COLLATE "C" PRIMARY KEY,
    user_id         TEXT COLLATE "C" NOT NULL UNIQUE REFERENCES users (id) ON DELETE CASCADE,
    state           TEXT COLLATE "C" NOT NULL CHECK (state IN ('looking', 'done', 'cancelled')),
    apply_confident BOOLEAN NOT NULL,
    note            TEXT COLLATE "C",
    not_before      BIGINT NOT NULL DEFAULT 0,
    attempts        BIGINT NOT NULL DEFAULT 0,
    served_at       BIGINT NOT NULL DEFAULT 0,
    created_at      BIGINT NOT NULL
);

CREATE TABLE match_pause (
    id    BIGINT PRIMARY KEY CHECK (id = 1),
    until BIGINT NOT NULL
);

CREATE TABLE match_items (
    run_id        TEXT COLLATE "C" NOT NULL REFERENCES match_runs (id) ON DELETE CASCADE,
    work_id       TEXT COLLATE "C" NOT NULL REFERENCES works (id) ON DELETE CASCADE,
    position      BIGINT NOT NULL,
    state         TEXT COLLATE "C" NOT NULL DEFAULT 'waiting'
                  CHECK (state IN ('waiting', 'proposed', 'unmatched', 'applied', 'skipped', 'failed')),
    proposal      TEXT COLLATE "C",
    confident     BOOLEAN NOT NULL DEFAULT FALSE,
    note          TEXT COLLATE "C",
    cover_id      BIGINT,
    cover_replace BOOLEAN NOT NULL DEFAULT FALSE,
    PRIMARY KEY (run_id, work_id)
);
CREATE INDEX match_items_by_state ON match_items (run_id, state, position);
CREATE INDEX match_items_by_work ON match_items (work_id);
CREATE INDEX match_items_covers ON match_items (run_id) WHERE cover_id IS NOT NULL;

CREATE TABLE match_tried (
    work_id TEXT COLLATE "C" PRIMARY KEY REFERENCES works (id) ON DELETE CASCADE,
    at      BIGINT NOT NULL
);

CREATE TABLE api_keys (
    id           TEXT COLLATE "C" PRIMARY KEY,
    user_id      TEXT COLLATE "C" NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    name         TEXT COLLATE "C" NOT NULL,
    hash         TEXT COLLATE "C" NOT NULL UNIQUE,
    read_only    BOOLEAN NOT NULL,
    passkey_id   TEXT COLLATE "C",
    created_at   BIGINT NOT NULL,
    expires_at   BIGINT,
    last_used_at BIGINT
);
CREATE INDEX api_keys_by_user ON api_keys (user_id);

CREATE TABLE webhooks (
    id            TEXT COLLATE "C" PRIMARY KEY,
    name          TEXT COLLATE "C" NOT NULL,
    url           BYTEA NOT NULL,
    secret        BYTEA NOT NULL,
    events        TEXT COLLATE "C" NOT NULL,
    enabled       BOOLEAN NOT NULL,
    created_at    BIGINT NOT NULL,
    last_at       BIGINT,
    last_event    TEXT COLLATE "C",
    last_ok       BOOLEAN,
    last_status   BIGINT,
    last_error    TEXT COLLATE "C",
    last_attempts BIGINT
);

CREATE TABLE annotations (
    id           TEXT COLLATE "C" PRIMARY KEY,
    user_id      TEXT COLLATE "C" NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    edition_id   TEXT COLLATE "C" NOT NULL REFERENCES editions (id) ON DELETE CASCADE,
    kind         TEXT COLLATE "C" NOT NULL CHECK (kind IN ('highlight', 'bookmark')),
    page         BIGINT CHECK (page >= 1),
    chapter      BIGINT CHECK (chapter >= 0),
    chapter_path TEXT COLLATE "C",
    start_offset BIGINT CHECK (start_offset >= 0),
    end_offset   BIGINT,
    quote        TEXT COLLATE "C",
    prefix       TEXT COLLATE "C",
    suffix       TEXT COLLATE "C",
    heading      TEXT COLLATE "C",
    colour       TEXT COLLATE "C" CHECK (colour IN ('yellow', 'green', 'blue', 'pink')),
    note         TEXT COLLATE "C" NOT NULL,
    created_at   BIGINT NOT NULL,
    updated_at   BIGINT NOT NULL,
    CHECK ((page IS NULL) <> (chapter IS NULL)),
    CHECK ((kind = 'highlight') = (colour IS NOT NULL))
);
CREATE INDEX annotations_by_owner ON annotations (user_id, edition_id);
CREATE INDEX annotations_by_edition ON annotations (edition_id);
CREATE UNIQUE INDEX annotations_one_bookmark_a_page ON annotations (user_id, edition_id, page)
    WHERE page IS NOT NULL;

CREATE TABLE fonts (
    id         TEXT COLLATE "C" PRIMARY KEY,
    user_id    TEXT COLLATE "C" NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    name       TEXT COLLATE "C" NOT NULL,
    format     TEXT COLLATE "C" NOT NULL CHECK (format IN ('ttf', 'otf', 'woff')),
    size       BIGINT NOT NULL CHECK (size > 0),
    data       BYTEA NOT NULL,
    created_at BIGINT NOT NULL
);
CREATE INDEX fonts_by_owner ON fonts (user_id);

CREATE TABLE goals (
    user_id         TEXT COLLATE "C" PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    books_per_year  BIGINT CHECK (books_per_year BETWEEN 1 AND 1000),
    minutes_per_day BIGINT CHECK (minutes_per_day BETWEEN 1 AND 1440)
);

CREATE TABLE home_layouts (
    user_id    TEXT COLLATE "C" PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    sections   TEXT COLLATE "C" NOT NULL, -- JSON
    updated_at BIGINT NOT NULL
);

CREATE TABLE server_traffic (
    at                    BIGINT PRIMARY KEY,
    sent_bytes            BIGINT NOT NULL,
    peak_bytes_per_second BIGINT NOT NULL
);

CREATE TABLE server_failures (
    id     BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,
    at     BIGINT NOT NULL,
    method TEXT COLLATE "C" NOT NULL,
    route  TEXT COLLATE "C" NOT NULL,
    status BIGINT NOT NULL,
    code   TEXT COLLATE "C",
    stream BOOLEAN NOT NULL
);
CREATE INDEX server_failures_by_time ON server_failures (at);

CREATE TABLE email_settings (
    id                BIGINT PRIMARY KEY CHECK (id = 1),
    host              TEXT COLLATE "C" NOT NULL,
    port              BIGINT NOT NULL CHECK (port BETWEEN 1 AND 65535),
    security          TEXT COLLATE "C" NOT NULL CHECK (security IN ('tls', 'starttls', 'none')),
    username          TEXT COLLATE "C",
    password          BYTEA,
    from_address      TEXT COLLATE "C" NOT NULL,
    from_name         TEXT COLLATE "C" NOT NULL,
    enabled           BOOLEAN NOT NULL,
    max_attachment_mb BIGINT NOT NULL CHECK (max_attachment_mb BETWEEN 1 AND 100),
    updated_at        BIGINT NOT NULL
);

CREATE TABLE account_emails (
    user_id         TEXT COLLATE "C" PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    address         TEXT COLLATE "C",
    pending         TEXT COLLATE "C",
    code_hash       TEXT COLLATE "C",
    code_expires_at BIGINT,
    code_tries      BIGINT NOT NULL DEFAULT 0,
    sent            BIGINT NOT NULL DEFAULT 0,
    sent_since      BIGINT NOT NULL DEFAULT 0
);
CREATE INDEX account_emails_by_address ON account_emails (address COLLATE nocase);

CREATE TABLE notification_preferences (
    user_id          TEXT COLLATE "C" PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    request_answered BOOLEAN NOT NULL,
    new_episodes     BOOLEAN NOT NULL
);

CREATE TABLE password_resets (
    token_hash TEXT COLLATE "C" PRIMARY KEY,
    user_id    TEXT COLLATE "C" NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    created_at BIGINT NOT NULL,
    expires_at BIGINT NOT NULL,
    used_at    BIGINT
);
CREATE INDEX password_resets_by_user ON password_resets (user_id, created_at);

CREATE TABLE ereader_devices (
    id         TEXT COLLATE "C" PRIMARY KEY,
    user_id    TEXT COLLATE "C" NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    name       TEXT COLLATE "C" NOT NULL,
    address    TEXT COLLATE "C" NOT NULL,
    created_at BIGINT NOT NULL,
    UNIQUE (user_id, address)
);

CREATE TABLE ereader_sends (
    id          TEXT COLLATE "C" PRIMARY KEY,
    user_id     TEXT COLLATE "C" NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    edition_id  TEXT COLLATE "C" NOT NULL,
    title       TEXT COLLATE "C" NOT NULL,
    device      TEXT COLLATE "C" NOT NULL,
    address     TEXT COLLATE "C" NOT NULL,
    state       TEXT COLLATE "C" NOT NULL CHECK (state IN ('queued', 'sending', 'accepted', 'failed')),
    error       TEXT COLLATE "C",
    created_at  BIGINT NOT NULL,
    finished_at BIGINT
);
CREATE INDEX ereader_sends_by_user ON ereader_sends (user_id, created_at);

CREATE TABLE audio_jobs (
    id           TEXT COLLATE "C" PRIMARY KEY,
    edition_id   TEXT COLLATE "C" NOT NULL REFERENCES editions (id) ON DELETE CASCADE,
    kind         TEXT COLLATE "C" NOT NULL
                 CHECK (kind IN ('combine', 'embed', 'check', 'restore_chapters', 'restore_tracks')),
    options      TEXT COLLATE "C" NOT NULL DEFAULT '{}',
    state        TEXT COLLATE "C" NOT NULL
                 CHECK (state IN ('queued', 'running', 'completed', 'failed', 'cancelled')),
    progress     BIGINT NOT NULL DEFAULT 0,
    error        TEXT COLLATE "C",
    outputs      TEXT COLLATE "C" NOT NULL DEFAULT '[]',
    requested_by TEXT COLLATE "C",
    created_at   BIGINT NOT NULL,
    started_at   BIGINT,
    finished_at  BIGINT
);
CREATE INDEX audio_jobs_by_edition ON audio_jobs (edition_id, created_at);
CREATE UNIQUE INDEX audio_jobs_one_unfinished_per_edition ON audio_jobs (edition_id)
    WHERE state IN ('queued', 'running');

CREATE TABLE audio_checks (
    file_id     TEXT COLLATE "C" PRIMARY KEY,
    edition_id  TEXT COLLATE "C" NOT NULL REFERENCES editions (id) ON DELETE CASCADE,
    fingerprint TEXT COLLATE "C" NOT NULL,
    hash        TEXT COLLATE "C",
    error       TEXT COLLATE "C",
    checked_at  BIGINT NOT NULL
);
CREATE INDEX audio_checks_by_hash ON audio_checks (hash);

CREATE TABLE instance (
    id                     BIGINT PRIMARY KEY CHECK (id = 1),
    max_users              BIGINT CHECK (max_users >= 1),
    max_libraries          BIGINT CHECK (max_libraries >= 0),
    max_storage_bytes      BIGINT CHECK (max_storage_bytes >= 0),
    monthly_transfer_bytes BIGINT CHECK (monthly_transfer_bytes >= 0),
    max_bytes_per_second   BIGINT CHECK (max_bytes_per_second >= 1024),
    max_conversions        BIGINT CHECK (max_conversions >= 0),
    suspended_at           BIGINT,
    suspension_message     TEXT COLLATE "C",
    name                   TEXT COLLATE "C",
    accent_color           TEXT COLLATE "C",
    support_url            TEXT COLLATE "C",
    logo                   BYTEA,
    logo_hash              TEXT COLLATE "C"
);
INSERT INTO instance (id) VALUES (1);

CREATE TABLE instance_transfer (
    month TEXT COLLATE "C" PRIMARY KEY,
    bytes BIGINT NOT NULL
);

CREATE TABLE added_folders (
    path TEXT COLLATE "C" PRIMARY KEY
);

CREATE TABLE plugins (
    id             TEXT COLLATE "C" PRIMARY KEY,
    plugin_key     TEXT COLLATE "C" NOT NULL UNIQUE,
    address        BYTEA NOT NULL,
    manifest       TEXT COLLATE "C" NOT NULL,
    approved       TEXT COLLATE "C",
    enabled        BOOLEAN NOT NULL,
    secret         BYTEA,
    settings       BYTEA,
    created_at     BIGINT NOT NULL,
    last_run_at    BIGINT,
    last_at        BIGINT,
    last_operation TEXT COLLATE "C",
    last_ok        BOOLEAN,
    last_error     TEXT COLLATE "C"
);
