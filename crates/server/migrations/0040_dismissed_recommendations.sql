-- Books a person has asked not to be recommended. See
-- docs/decisions/0038-home-and-recommendations.md.
CREATE TABLE dismissed_recommendations (
    user_id      TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    work_id      TEXT NOT NULL REFERENCES works (id) ON DELETE CASCADE,
    dismissed_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, work_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX dismissed_recommendations_by_work ON dismissed_recommendations (work_id);
