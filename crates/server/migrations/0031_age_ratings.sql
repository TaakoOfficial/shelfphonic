-- The youngest age a book suits, and the most an account may see. Null is unrated, and
-- for an account, no limit.
ALTER TABLE works ADD COLUMN age_rating INTEGER CHECK (age_rating IS NULL OR age_rating BETWEEN 0 AND 18);
ALTER TABLE users ADD COLUMN max_age_rating INTEGER
    CHECK (max_age_rating IS NULL OR max_age_rating BETWEEN 0 AND 18);
-- Whether an account with a limit sees books that have no rating.
ALTER TABLE users ADD COLUMN allow_unrated INTEGER NOT NULL DEFAULT 0;
