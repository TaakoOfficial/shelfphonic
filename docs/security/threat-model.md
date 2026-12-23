# Threat model

## What is protected

Accounts and sessions; private reading history; the media itself; the host's
filesystem; later, provider credentials.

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
| Password hashing used to exhaust CPU or RAM | Concurrent hashes capped; password length capped | Done |
| Stolen refresh token | Single use, stored hashed; replaying an old one revokes the session | Done |
| Stolen access token | 15 minutes, and the session is checked on every request, so revocation is immediate | Done |
| Someone else completes first-run setup | Optional `SHELFPHONIC_SETUP_TOKEN`; setup is atomic and closes for good | Done, opt-in |
| CSRF | Changes need a bearer header; cookies count only for `GET`/`HEAD`; `SameSite=Strict` | Done |
| XSS from metadata | Descriptions reduced to plain text at import; Svelte escaping; CSP with no inline script; `nosniff` | Done |
| Reading across libraries | Catalog queries all take the caller's scope; covers and files included; 404 instead of 403 | Done |
| Path traversal | Validated key type, then resolved-path containment check | Done |
| Admin session used to read arbitrary host folders | Optional `SHELFPHONIC_MEDIA_ROOTS` allow-list | Done, opt-in |
| Decompression bomb in EPUB | Every entry read has a hard byte cap regardless of declared size; nothing is extracted to disk | Done |
| XML entity expansion | The parser does not expand custom entities | Done |
| Image bomb | Dimension and allocation limits before decode | Done |
| Hostile audio container | FFprobe in its own process with timeout, output cap, demuxer allow-list, `file` protocol only | Done |
| Spoofed `X-Forwarded-For` | Ignored unless the peer is in `SHELFPHONIC_TRUSTED_PROXIES` | Done |
| Secrets in logs | Tokens, passwords and query strings are never logged | Done |
| Vulnerable dependency | `cargo deny` and `pnpm audit` in CI | Done |
| SSRF through feeds, covers, remote sources | One guarded HTTP client, required before any outbound feature | Phase 3 |
| Provider credentials at rest | Encrypted with a key kept outside the database | Phase 3 |
| Malicious plugin | WebAssembly isolation, declared permissions | Later |

## Accepted risks

- FFmpeg runs with the server's own privileges. The container's non-root user and a
  read-only media mount limit the damage. A stronger sandbox is in the backlog.
- Without HTTPS, everything including passwords is readable on the network. The server
  does not terminate TLS; the installation guide requires a proxy for remote access.
- Rate-limit counters live in memory and reset on restart.
