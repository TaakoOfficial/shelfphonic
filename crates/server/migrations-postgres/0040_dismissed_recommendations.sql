-- As migrations/0040_dismissed_recommendations.sql.

CREATE TABLE dismissed_recommendations (
    user_id      TEXT COLLATE "C" NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    work_id      TEXT COLLATE "C" NOT NULL REFERENCES works (id) ON DELETE CASCADE,
    dismissed_at BIGINT NOT NULL,
    PRIMARY KEY (user_id, work_id)
);
CREATE INDEX dismissed_recommendations_by_work ON dismissed_recommendations (work_id);
