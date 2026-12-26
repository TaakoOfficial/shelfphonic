-- A plugin may be where a library's folder is, where many books are looked up and may ask for
-- more than a scan. What is waiting to be told to a plugin is kept, so that a restart loses
-- none of it. See docs/decisions/0044-plugins.md.

-- The list of kinds of folder is changed by replacing the column; see 0005 and 0016.
ALTER TABLE storage_locations
    ADD COLUMN kind TEXT NOT NULL DEFAULT 'local' CHECK (kind IN ('local', 's3', 'webdav', 'plugin'));
UPDATE storage_locations SET kind = provider;
ALTER TABLE storage_locations DROP COLUMN provider;
ALTER TABLE storage_locations RENAME COLUMN kind TO provider;

-- A plugin that a library reads from can't be removed first.
CREATE TABLE plugin_locations (
    location_id TEXT PRIMARY KEY REFERENCES storage_locations (id) ON DELETE CASCADE,
    plugin_id   TEXT NOT NULL REFERENCES plugins (id),
    -- The folder within what the plugin offers; empty for all of it.
    folder      TEXT NOT NULL
) STRICT;
CREATE INDEX plugin_locations_by_plugin ON plugin_locations (plugin_id);

-- Events name books and libraries, never people or secrets.
CREATE TABLE plugin_deliveries (
    id         TEXT PRIMARY KEY,
    plugin_id  TEXT NOT NULL REFERENCES plugins (id) ON DELETE CASCADE,
    -- The permission the event takes, checked again before it is sent.
    permission TEXT NOT NULL,
    input      TEXT NOT NULL,
    attempts   INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
) STRICT;
CREATE INDEX plugin_deliveries_by_plugin ON plugin_deliveries (plugin_id, created_at, id);

-- When a plugin last had each thing done for it, which limits how often it may ask.
CREATE TABLE plugin_actions (
    plugin_id TEXT NOT NULL REFERENCES plugins (id) ON DELETE CASCADE,
    action    TEXT NOT NULL,
    -- What it was done to, or empty.
    target    TEXT NOT NULL,
    at        INTEGER NOT NULL,
    PRIMARY KEY (plugin_id, action, target)
) STRICT;

-- A run over many books asks one source: a built-in one by its name, or a metadata plugin by
-- its id. A cover a plugin has is named by cover_ref, with cover_id 0 while it waits.
ALTER TABLE match_runs ADD COLUMN source TEXT NOT NULL DEFAULT 'openlibrary';
ALTER TABLE match_items ADD COLUMN cover_ref TEXT;
