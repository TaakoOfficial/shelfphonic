# 0033. Webhooks

## Context

Home automation and chat tools want to hear about new books, requests and failed backups without
asking over and over.

## Decision

Administrators list addresses, and for each what it is told: books added by a scan
(`books.added`), a scan ending (`scan.finished`), a book asked for (`request.created`) or answered
(`request.answered`), and a scheduled backup failing (`backup.failed`). There can be 20.

**Contents.** Ids, titles, authors, library names and counts. Never who asked, their note, the
reason for a decline, error messages or paths on the server. One scan makes one `books.added`,
naming at most 50 books and counting them all. A backup that keeps failing is told once, until one
succeeds.

**Signing.** Each webhook has a secret made by the server. `X-Shelfphonic-Signature` is
`sha256=` and the HMAC-SHA-256 of `<X-Shelfphonic-Timestamp>.<body>`. The receiver checks it and
that the timestamp is recent. Retries have the same id in `X-Shelfphonic-Delivery` and in the
body, and a new timestamp.

**At rest.** The address, which often holds a token, and the secret are sealed with `secrets.key`
as bucket keys are. The API shows only the scheme and host of an address, and a secret only when
it is made.

**Where they may go.** The guarded outbound client, with its own list, `SHELFPHONIC_WEBHOOK_ALLOW`:
public addresses over https, listed networks over https or http. No redirects, no proxy, names
checked at each connection, ten seconds for the whole exchange, and at most 64 KiB of answer, which
is thrown away.

**Not in the way.** Raising an event puts it on a queue of 256 and returns. One task sorts events
into a queue of 100 for each webhook, each emptied by its own task, so a slow receiver delays only
itself. Network errors, timeouts, 408, 429 and 5xx are tried again after 2 and 10 seconds; other
answers are not. What doesn't fit a queue is dropped and logged. One person can set off ten `request.created` events in an hour, so that asking
and withdrawing over and over floods nobody.

**Seen.** Each webhook keeps the result of its latest attempt, and can be sent a test, which is
tried once while the administrator waits. Changes are in the audit log. API keys can't manage
webhooks ([ADR 0032](0032-api-keys.md)).

## Consequences

Deliveries are not durable: a restart loses what was waiting, and a receiver that is down for more
than a few seconds misses events. A table of pending deliveries would fix that and can be added
without changing what receivers see. Retries can arrive twice; the delivery id tells them apart.
An administrator learns from the result whether an allowed address answered, and with what status,
but never what it said.
