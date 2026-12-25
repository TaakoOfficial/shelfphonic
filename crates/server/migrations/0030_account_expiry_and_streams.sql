-- When an account stops working, and how many things it may play at once.
ALTER TABLE users ADD COLUMN expires_at INTEGER;
ALTER TABLE users ADD COLUMN max_streams INTEGER CHECK (max_streams IS NULL OR max_streams > 0);

-- The one definition of an account that may be signed in to or act: every credential is
-- checked against this, never against `users` alone.
CREATE VIEW usable_accounts AS
SELECT * FROM users
WHERE is_active = 1
  AND (expires_at IS NULL OR expires_at > CAST(unixepoch('subsec') * 1000 AS INTEGER));
