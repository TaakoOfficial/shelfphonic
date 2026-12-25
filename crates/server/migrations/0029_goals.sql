-- What a person wants to read or hear. Only the targets are kept: progress is worked out
-- from recorded listening and finished books whenever it is asked for.
CREATE TABLE goals (
    user_id        TEXT PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    books_per_year INTEGER CHECK (books_per_year BETWEEN 1 AND 1000),
    minutes_per_day INTEGER CHECK (minutes_per_day BETWEEN 1 AND 1440)
) STRICT;
