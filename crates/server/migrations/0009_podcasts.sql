-- Podcasts. See docs/decisions/0013-podcasts.md. Not part of libraries: nothing here is a
-- file of anyone's, and scans never look at it.
ALTER TABLE users ADD COLUMN can_manage_podcasts INTEGER NOT NULL DEFAULT 0;

CREATE TABLE podcasts (
    id             TEXT PRIMARY KEY,
    -- May carry the secret of a private feed, so only those who manage podcasts see it.
    feed_url       TEXT NOT NULL UNIQUE,
    title          TEXT NOT NULL,
    author         TEXT NOT NULL DEFAULT '',
    description    TEXT NOT NULL DEFAULT '[]', -- JSON, show notes reduced to text and links
    site_url       TEXT,
    artwork_url    TEXT,
    cover_hash     TEXT,
    cover_width    INTEGER,
    cover_height   INTEGER,
    auto_download  INTEGER NOT NULL DEFAULT 0 CHECK (auto_download IN (0, 1)),
    -- How many automatically downloaded episodes are kept. 0 keeps them all.
    keep           INTEGER NOT NULL DEFAULT 0 CHECK (keep >= 0),
    etag           TEXT,
    last_modified  TEXT,
    -- The last attempt, and the last that succeeded.
    checked_at     INTEGER,
    refreshed_at   INTEGER,
    last_error     TEXT,
    created_at     INTEGER NOT NULL
) STRICT;

CREATE TABLE episodes (
    id             TEXT PRIMARY KEY,
    podcast_id     TEXT NOT NULL REFERENCES podcasts (id) ON DELETE CASCADE,
    guid           TEXT NOT NULL,
    title          TEXT NOT NULL,
    notes          TEXT NOT NULL,   -- JSON, as the description of a podcast
    audio_url      TEXT NOT NULL,
    audio_type     TEXT NOT NULL,
    size           INTEGER,         -- as the feed says
    duration_ms    INTEGER,         -- as the feed says
    published_at   INTEGER NOT NULL,
    season         INTEGER,
    number         INTEGER,
    download       TEXT NOT NULL DEFAULT 'none'
                   CHECK (download IN ('none', 'queued', 'downloading', 'done', 'failed')),
    -- Downloaded by the podcast's setting rather than by a person, so retention may remove it.
    download_auto  INTEGER NOT NULL DEFAULT 0,
    download_error TEXT,
    file_size      INTEGER,
    queued_at      INTEGER,
    created_at     INTEGER NOT NULL,
    UNIQUE (podcast_id, guid)
) STRICT;
CREATE INDEX episodes_by_date ON episodes (podcast_id, published_at DESC, id);
CREATE INDEX episodes_waiting ON episodes (download, queued_at) WHERE download <> 'none';

-- The same rules as `progress`; see ADR 0006.
CREATE TABLE episode_progress (
    user_id     TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    episode_id  TEXT NOT NULL REFERENCES episodes (id) ON DELETE CASCADE,
    position_ms INTEGER NOT NULL CHECK (position_ms >= 0),
    finished    INTEGER NOT NULL CHECK (finished IN (0, 1)),
    -- The length as this person's player measured it. Feeds are often wrong about it.
    duration_ms INTEGER,
    updated_at  INTEGER NOT NULL,
    started_at  INTEGER NOT NULL,
    finished_at INTEGER,
    PRIMARY KEY (user_id, episode_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX episode_progress_by_episode ON episode_progress (episode_id);
CREATE INDEX episode_progress_by_time ON episode_progress (user_id, updated_at);

CREATE TABLE episode_sessions (
    id          TEXT PRIMARY KEY,
    user_id     TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    episode_id  TEXT NOT NULL REFERENCES episodes (id) ON DELETE CASCADE,
    device      TEXT NOT NULL,
    day         TEXT NOT NULL,
    start_ms    INTEGER NOT NULL,
    position_ms INTEGER NOT NULL,
    listened_ms INTEGER NOT NULL,
    started_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL
) STRICT;
CREATE INDEX episode_sessions_by_user ON episode_sessions (user_id, updated_at);
CREATE INDEX episode_sessions_by_episode ON episode_sessions (episode_id);
