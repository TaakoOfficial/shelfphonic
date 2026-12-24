-- Apps play episodes through sessions, as they do books. A session that can stream keeps
-- the sign-in behind it; see `listening_sessions`.
ALTER TABLE episode_sessions ADD COLUMN auth_session_id TEXT REFERENCES sessions (id) ON DELETE SET NULL;
ALTER TABLE episode_sessions ADD COLUMN player TEXT NOT NULL DEFAULT '';
ALTER TABLE episode_sessions ADD COLUMN closed_at INTEGER;
CREATE INDEX episode_sessions_by_sign_in ON episode_sessions (auth_session_id);
