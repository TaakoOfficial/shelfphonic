# Database design

SQLite in WAL mode by default, or PostgreSQL; see [ADR 0045](../decisions/0045-postgresql.md).
The definitions are [`crates/server/migrations`](../../crates/server/migrations) and
[`migrations-postgres`](../../crates/server/migrations-postgres), which change together: a new
migration is added to both under the same number.

Conventions: ids are UUIDv7 text, timestamps are integer milliseconds since the Unix
epoch (UTC), durations are integer milliseconds.

```text
libraries --< storage_locations --< editions --< media_files
    |                                  |  \--< chapters
    |                                  \--< edition_narrators >-- people
    \--< works --< editions
           |--< work_authors >-- people
           |--< work_series  >-- series
           |--< work_genres  >-- genres
           \--- works_fts (search)

progress, reading, bookmarks, listening_sessions: for a user and an edition
lists --< list_items >-- editions        a list belongs to a library, a playlist to a user

users --- totp --< recovery_codes
users --< sessions        users >--< libraries (user_libraries)
users --< app_passwords
users --< koreader_places     media_files --- koreader_files
jobs                      audit_log
```

| Concept | Meaning |
|---|---|
| **Work** | The book as a reader thinks of it. Title, authors, series, description, genres |
| **Edition** | One concrete version: an M4B by a given narrator, an EPUB, a PDF. Publisher, ISBN, ASIN, language, narrators |
| **Media file** | One object in storage. A 30-track MP3 audiobook is one edition with 30 files |
| **Storage location** | A provider plus a root. A library can have several |

A work belongs to exactly one library, because library access is the permission
boundary. See [ADR 0004](../decisions/0004-works-and-editions.md).

**Locks.** `works.locked_fields` and `editions.locked_fields` hold the names of fields
a person has edited. Scans and future metadata providers skip them.

**Identity across moves.** Each file has a fingerprint: BLAKE3 over its size, first
64 KiB and last 64 KiB. An edition's fingerprint combines its files'. A new edition
matching a vanished one takes over the old record, keeping ids, edits and
progress.

**Search.** `works_fts` is an FTS5 table rewritten in the same transaction as the work.
It ignores diacritics and matches prefixes. `works_terms` is a view of that index's words,
which search compares a misspelled word with. On PostgreSQL `works_fts` holds a `tsvector` for
each work and `works_terms` is a table that a trigger keeps.

**Smart collections.** `smart_collections` holds rules as JSON. Membership is not stored; see
[ADR 0014](../decisions/0014-statistics-and-smart-collections.md).

**Progress.** The newest report wins; see [ADR 0006](../decisions/0006-progress.md).

**Reading.** `reading` holds the place in an ebook or comic, apart from `progress`, which counts
in time. Migration 0020 adds a nullable `app_location` to the same row. A newer browser
or KOReader write clears it in the same update. The view `activity` puts the two together
for Continue listening and reading. See
[ADR 0010](../decisions/0010-reading.md).

**History.** `listening_sessions` has a row for each stretch of listening, in an app or in the
web player: how long, from where to where, and on which device. `bookmarks` holds a title for a second of an edition.
`annotations` holds highlights, notes and page bookmarks; `annotation_removals` and
`bookmark_removals` remember what was removed, so that a late request does not bring it back.

**Two-step sign-in.** `totp` holds an account's authenticator secret, encrypted, with the last
time step used and the count of wrong codes; `recovery_codes` holds hashes. See
[ADR 0012](../decisions/0012-two-factor.md).

**Lists.** `lists` holds collections (no owner) and playlists; see
[ADR 0009](../decisions/0009-lists.md).

**Podcasts.** `podcasts` holds a feed and its settings, `episodes` what it lists and the state of
the server's copy, `episode_progress` each person's place, and `episode_sessions` their history.
See [ADR 0013](../decisions/0013-podcasts.md).

**Requests.** `book_requests` is what people have asked for, with the answer and, where one was
linked, the work. See [ADR 0022](../decisions/0022-book-requests.md).

**Free books.** `content_providers` says which sources are on and `content_downloads` is the queue
and history of added books; `libraries.added_books_folder` is where they go. See
[ADR 0019](../decisions/0019-content-sources.md).

**Hosting.** `instance` is one row with the limits, suspension and branding that a host set,
and `instance_transfer` the bytes sent each month. See
[ADR 0043](../decisions/0043-hosting-management.md).

Planned tables, not present: `provider_credentials`, `cache_entries`
(Phase 3).
