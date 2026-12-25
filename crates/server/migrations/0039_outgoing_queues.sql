-- What is waiting to be sent, so that a restart loses none of it. See
-- docs/decisions/0041-outgoing-email.md and 0033-webhooks.md.

-- Letters hold addresses, codes and password reset links, so all of one is sealed with
-- secrets.key. A row is removed when the mail server has taken it or nothing more is tried.
CREATE TABLE outgoing_letters (
    id         TEXT PRIMARY KEY,
    kind       TEXT NOT NULL,
    sealed     BLOB NOT NULL,
    attempts   INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL
) STRICT;

-- The bodies name books and libraries, never people or secrets. Addresses and signing
-- secrets stay sealed in webhooks.
CREATE TABLE webhook_deliveries (
    id         TEXT PRIMARY KEY,
    webhook_id TEXT NOT NULL REFERENCES webhooks (id) ON DELETE CASCADE,
    event      TEXT NOT NULL,
    body       TEXT NOT NULL,
    attempts   INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
) STRICT;
CREATE INDEX webhook_deliveries_by_webhook ON webhook_deliveries (webhook_id, created_at, id);

-- Books to e-readers already have rows. `handed_over` is set while the mail server may be
-- taking one, so that it isn't sent twice after a crash.
ALTER TABLE ereader_sends ADD COLUMN attempts INTEGER NOT NULL DEFAULT 0;
ALTER TABLE ereader_sends ADD COLUMN handed_over INTEGER NOT NULL DEFAULT 0 CHECK (handed_over IN (0, 1));
