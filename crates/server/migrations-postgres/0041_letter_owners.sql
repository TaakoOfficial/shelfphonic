-- Whose each waiting letter is, so that it goes with the account. See
-- docs/decisions/0041-outgoing-email.md.
ALTER TABLE outgoing_letters ADD COLUMN user_id TEXT COLLATE "C" REFERENCES users (id) ON DELETE CASCADE;
CREATE INDEX outgoing_letters_by_user ON outgoing_letters (user_id);
