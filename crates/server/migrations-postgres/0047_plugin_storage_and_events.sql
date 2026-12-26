-- As migrations/0047_plugin_storage_and_events.sql.

ALTER TABLE storage_locations DROP CONSTRAINT storage_locations_provider_check;
ALTER TABLE storage_locations ADD CONSTRAINT storage_locations_provider_check
    CHECK (provider IN ('local', 's3', 'webdav', 'plugin'));

CREATE TABLE plugin_locations (
    location_id TEXT COLLATE "C" PRIMARY KEY REFERENCES storage_locations (id) ON DELETE CASCADE,
    plugin_id   TEXT COLLATE "C" NOT NULL REFERENCES plugins (id),
    folder      TEXT COLLATE "C" NOT NULL
);
CREATE INDEX plugin_locations_by_plugin ON plugin_locations (plugin_id);

CREATE TABLE plugin_deliveries (
    id         TEXT COLLATE "C" PRIMARY KEY,
    plugin_id  TEXT COLLATE "C" NOT NULL REFERENCES plugins (id) ON DELETE CASCADE,
    permission TEXT COLLATE "C" NOT NULL,
    input      TEXT COLLATE "C" NOT NULL,
    attempts   BIGINT NOT NULL DEFAULT 0,
    created_at BIGINT NOT NULL
);
CREATE INDEX plugin_deliveries_by_plugin ON plugin_deliveries (plugin_id, created_at, id);

CREATE TABLE plugin_actions (
    plugin_id TEXT COLLATE "C" NOT NULL REFERENCES plugins (id) ON DELETE CASCADE,
    action    TEXT COLLATE "C" NOT NULL,
    target    TEXT COLLATE "C" NOT NULL,
    at        BIGINT NOT NULL,
    PRIMARY KEY (plugin_id, action, target)
);

ALTER TABLE match_runs ADD COLUMN source TEXT COLLATE "C" NOT NULL DEFAULT 'openlibrary';
ALTER TABLE match_items ADD COLUMN cover_ref TEXT COLLATE "C";
