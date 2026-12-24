# Threat model

## What is protected

Accounts and sessions; private reading history; the media itself; the host's
filesystem; the keys to remote storage.

## Who might attack

1. **Anonymous internet user**: self-hosted servers are often exposed directly.
2. **Ordinary account holder** reaching for other libraries, users or admin rights.
3. **Author of a malicious file** that the scanner parses.
4. **Malicious website** open in a logged-in user's browser.

An administrator is trusted with everything the server process can read. Someone with
shell access to the host is out of scope.

## Threats and controls

| Threat | Control | State |
|---|---|---|
| Password guessing | Argon2id; attempts limited per client address and per account; same work done for unknown users | Done |
| Theft of a password a reading app keeps | A generated app password, not the account's: opens the OPDS catalogue only, read-only, stored hashed, revocable alone, gone when the account password changes; see [ADR 0011](../decisions/0011-opds.md) | Done |
| Guessing app passwords | 80 random bits; failures limited like sign-ins | Done |
| Borrowed session leaving a lasting way in | Making an app password asks for the account password | Done |
| Hostile metadata breaking out of an OPDS feed | All text escaped; characters XML forbids are dropped | Done |
| Stolen or reused password | Optional two-step sign-in with an authenticator app (RFC 6238); see [ADR 0012](../decisions/0012-two-factor.md) | Done, opt-in |
| Guessing the six digits | Five wrong codes lock them for ten minutes, doubling to a day; counted per account and kept across restarts | Done |
| Replaying a code that was seen | Each time step is accepted once; recovery codes are deleted when used | Done |
| Secrets of authenticators read from a copy of the database | Encrypted with `secrets.key`, bound to the account; recovery codes of 80 bits stored hashed. Without the key, codes are refused, not skipped | Done |
| Phone apps used to skip the second step | The app sign-in wants the code typed after the password, and refuses a password alone | Done |
| Stolen session used to change the second step | Setting up asks for the password; turning off and new recovery codes ask for the password and a code; administrators can't reset their own | Done |
| Metrics telling outsiders about the server | Off unless a token of 16 characters or more is set; compared in constant time; counts only, with no names, paths or addresses | Done, opt-in |
| Password hashing used to exhaust CPU or RAM | Concurrent hashes capped; password length capped; costly imported hashes refused | Done |
| Stolen refresh token | Single use, stored hashed; replaying an old one revokes the session once its successor has been used | Done |
| Stolen access token | 15 minutes, and the session is checked on every request, so revocation is immediate | Done |
| Someone else completes first-run setup | Optional `SHELFPHONIC_SETUP_TOKEN`; setup is atomic and closes for good | Done, opt-in |
| CSRF | Changes need a bearer header; cookies count only for `GET`/`HEAD`; `SameSite=Strict` | Done |
| XSS from metadata | Descriptions reduced to plain text at import; Svelte escaping; CSP with no inline script; `nosniff` | Done |
| Reading across libraries | Catalog queries all take the caller's scope; covers and files included; 404 instead of 403 | Done |
| Path traversal | Validated key type, then resolved-path containment check | Done |
| Admin session used to read arbitrary host folders | Optional `SHELFPHONIC_MEDIA_ROOTS` allow-list | Done, opt-in |
| Decompression bomb in EPUB | Every entry read has a hard byte cap regardless of declared size; nothing is extracted to disk | Done |
| Hostile or oversized backup to import | Administrators only; the upload and the database inside are each capped at 4 GB whatever size is declared; opened read-only with untrusted schema functions off | Done |
| Password hashes in an uploaded backup | Only its database is kept, until imported or discarded, an hour at most; removed at start | Done |
| Import used to widen someone's access | Rules in [ADR 0008](../decisions/0008-import.md); every new account is in the preview and the audit log | Done |
| Script in a book, taking over the reader's session | The chapter is never shown as sent: a new page is built from an allow-list, in a frame that can't run scripts. Entries are sent only as plain text or images, with `sandbox; default-src 'none'` in case one is opened by itself; see [ADR 0010](../decisions/0010-reading.md) | Done |
| A book calling out to the internet | Only pictures from inside the book are given an address; stylesheets keep typography and nothing that loads; links out of the book don't open. The app's content security policy is unchanged and allows its own origin only | Done |
| Oversized EPUB or CBZ read in the browser | At most 50,000 entries, a cap on every entry read and on the pages of a comic; a picture is sent only if its first bytes say it is one | Done |
| Hostile PDF | Drawn by pdf.js with no document scripts, forms or WebAssembly, and a cap on picture size; links and annotations aren't shown | Done |
| XML entity expansion | The parser does not expand custom entities | Done |
| Image bomb | Dimension and allocation limits before decode | Done |
| Hostile audio container | FFprobe in its own process with timeout, output cap, demuxer allow-list, `file` protocol only, or `http` only for a file in a bucket | Done |
| Other programs reading a remote file through the address a scan opens | Loopback only, at a random 256-bit path, closed once the file is read. Someone with a shell on the host could see the path, which is out of scope | Done |
| Hostile audio while converting it | FFmpeg in its own process with the same demuxer and protocol allow-lists; output goes to one listener, nothing is written to disk | Done |
| Converting used to exhaust the server | Signed-in people with access to the book only; a limit on conversions at once; one is ended when nothing is read for 10 minutes | Done |
| Spoofed `X-Forwarded-For` | Ignored unless the peer is in `SHELFPHONIC_TRUSTED_PROXIES` | Done |
| Leaked playback address | Random, opens one book's audio, dies with the sign-in, on close or after 24 idle hours; see [ADR 0007](../decisions/0007-app-api.md) | Done |
| Access token in an address | Accepted only for files; 15 minutes | Done |
| Secrets in logs | Tokens, passwords, app passwords, playback addresses and query strings are never logged | Done |
| Vulnerable dependency | `cargo deny` and `pnpm audit` in CI | Done |
| SSRF through feeds, covers, remote sources | One guarded client: public addresses only, plus networks the operator lists; never link-local or known cloud metadata addresses; names checked at each connection; no redirects or proxies | Done for S3 |
| Provider credentials at rest | AES-256-GCM with a key file outside the database, bound to the row; never returned by the API or logged | Done |
| Malicious plugin | WebAssembly isolation, declared permissions | Later |

## Accepted risks

- FFmpeg runs with the server's own privileges. The container's non-root user and a
  read-only media mount limit the damage. A stronger sandbox is in the backlog.
- The PDF and picture code of pdf.js and of the browser parses hostile input. They are kept up to
  date rather than contained further.
- A comic's picture is decoded by the reader's browser. A huge one can use up its memory.
- Someone who may read a book can save what the browser shows, with or without *Download files*.
- Without HTTPS, everything including passwords is readable on the network. The server
  does not terminate TLS; the installation guide requires a proxy for remote access.
- With the API for apps switched on, a cover can be fetched without signing in by anyone who
  knows the book's id.
- A proxy may log playback addresses and `?token=`. Both expire, but keep such logs private.
- The limit on conversions is shared by everyone. One person can use all of it, and others then
  have to wait for a file their browser can't play.
- Reading apps send their app password with every request, readable on the network without HTTPS.
- Someone who knows a username can, with 200 wrong passwords, stop that person signing in for ten
  minutes. Reading apps with the right app password keep working.
- Rate-limit counters live in memory and reset on restart. The lock on wrong codes does not.
- Someone who has an account's password can keep its authenticator codes locked. The owner
  signs in with a recovery code and changes the password.
- Time-based codes can be phished: a fake page that passes a code on at once gets in.
- An administrator can reset anyone else's second step, and can already set their password.
