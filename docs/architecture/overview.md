# Architecture overview

Shelfphonic is one process: a Rust server that owns the database, runs background
jobs, serves the API, and serves the compiled web client from its own binary.
A household install needs that process, a data directory, FFmpeg, and nothing else.

## Crates

| Crate | Owns | Must not know about |
|---|---|---|
| `shelfphonic-storage` | `StorageProvider` trait, object keys, local filesystem provider | database, HTTP, media formats |
| `shelfphonic-media` | FFprobe/FFmpeg calls through [one launcher](../decisions/0024-media-tool-launcher.md), EPUB and comic parsing, folder-name parsing, cover processing | database, HTTP, libraries |
| `shelfphonic-server` | everything else, split into the modules below | - |

Server modules:

| Module | Responsibility |
|---|---|
| `config` | Environment and file configuration, validated at start |
| `db` | Queries for [SQLite or PostgreSQL](../decisions/0045-postgresql.md), connection pools, migrations, backup, restore, integrity check |
| `backups` | Schedules [verified database snapshots](../decisions/0025-scheduled-backups.md) and removes old scheduled copies, and keeps [encrypted ones](../decisions/0031-backup-uploads.md) elsewhere |
| `auth` | Passwords, two-step codes, passkeys, provider sign-in, sessions, tokens, rate limiting, request extractors |
| `catalog` | Works, editions, people, series: every read and write, permission-scoped |
| `scanner` | Listing, grouping, change and move detection, applying results |
| `progress` | Listening positions and the rule for conflicting reports |
| `reading` | Places in ebooks and comics |
| `listening` | Listening history: sessions apps play, and stretches reported afterwards |
| `bookmarks` | Places people marked in a recording |
| `lists` | Collections and playlists, and who may change them |
| `podcasts` | Feeds, episodes, downloads, streaming, and places in episodes |
| `content` | Sources of free books, the queue of books being fetched, and where they are put |
| `matching` | Looking up many books: the saved run, its worker, and the rule for a certain match |
| `smart` | Smart collections; the rules themselves are compiled in `catalog` |
| `statistics` | A person's own numbers, from listening sessions and finished books |
| `import` | Reads an Audiobookshelf backup and matches its people and books to those here |
| `plugins` | [Plugins](../decisions/0044-plugins.md): their descriptions, approval, signed calls and what their answers may do |
| `jobs` | Durable queue, cancel, pause, resume, crash recovery |
| `api` | Native `/api/v1` handlers. Thin: parse, authorize, call a module |
| `opds` | The OPDS catalogue for reading apps. Writes Atom and JSON; asks `catalog` and `auth` for everything |
| `koreader` | KOReader's progress sync: identifying ebooks, and translating places |
| `metrics` | Counts for Prometheus, behind a token |
| `web` | Embedded web client and security headers |

The Audiobookshelf layer, `abs`, is a sibling of `api` and calls the same modules. It may
translate shapes. It may not contain its own queries or rules. See
[ADR 0007](../decisions/0007-app-api.md).

## Scan pipeline

```text
health check -> list -> group into works/editions -> compare size + mtime with DB
   -> (changed only) fingerprint + probe, N at a time
   -> match against vanished editions by fingerprint (moves)
   -> one transaction per edition -> mark unseen editions missing
```

Rules that protect the library:

1. **An unreachable location changes nothing.** The scan fails, the location is
   marked offline, and its records stay as they were.
2. **An empty location is treated as unreachable** when the database expects files
   there. This is what an unmounted network share looks like. An administrator can
   confirm the location really is empty.
3. **A folder that could not be read is excluded** from missing-file detection.
4. **Scans never delete.** Vanished editions are marked missing; removing them is a
   separate administrator action.
5. **Restart-safe by construction.** Each edition commits by itself, and a repeated
   scan skips unchanged files. Pausing therefore stops the job, and resuming runs it
   again; there is no checkpoint format to corrupt.

## Concurrency

- Argon2, image decoding and directory walking run on the blocking pool behind
  semaphores or a single job, never on request threads.
- Probes run with bounded concurrency (`SHELFPHONIC_SCAN_WORKERS`).
- One scan runs at a time, and a library has at most one unfinished scan. A partial
  unique index enforces the second rule.
- SQLite has one writer connection and a pool of readers, so a transaction never
  fails while upgrading from read to write. On PostgreSQL every write takes one
  advisory lock first, so writers follow one another there too.

## Hosting

One server per customer. `hosting/` runs them on Docker hosts and talks to each only through
its management API; the server has no tenants and knows nothing of the host. See
[ADR 0043](../decisions/0043-hosting-management.md).

## Later deployment shapes

Streaming nodes and transcoding workers are optional ([ADR 0046](../decisions/0046-streaming-nodes.md)):
the same binary run as `shelfphonic node`, with no database. The primary redirects audio to a
node, the node asks the primary before and while it sends, and every rule stays in the primary.
The primary itself remains a single server.
