# Implementation backlog

Ordered by priority within each phase.

## Phase 1: foundation

- [x] Storage interface, local provider
- [x] Media probing, EPUB parsing, folder-name parsing, covers
- [x] Details from FB2, MOBI, AZW3 and PDF, and PDF covers from the first page
  ([ADR 0026](../decisions/0026-ebook-details.md); try real PDFs, and Poppler on Windows and macOS)
- [x] Schema, migrations, backup, restore, integrity check
- [x] Setup, login, sessions, users, roles, per-library access, audit log
- [x] Scanner: incremental, moves, missing files, cancel, pause, scheduled
- [x] Catalog API: browse, filter, search, edit with locks, merge, split
- [x] File delivery with byte ranges
- [x] Web client: setup, home, library, book, series, authors, activity, settings
- [x] CI, container, documentation, benchmarks

## Phase 2: Audiobookshelf replacement

1. Test Lissen and the official app on Android, ShelfPlayer or another on iOS ([steps](../abs-compatibility/README.md#testing-a-client))
2. ~~Conflict rules: newest action wins, not furthest position~~ (done, [ADR 0006](../decisions/0006-progress.md))
3. ~~Web player: persistent, chapters, speed, sleep timer, Media Session~~ (done);
   ~~play queue, series autoplay, stepping back after a pause~~ (done,
   [ADR 0035](../decisions/0035-continuous-listening.md); try them on a locked phone)
4. ~~Playback sessions, from apps and the web player, and a history page~~ (done)
5. ~~ABS routes: handshake, auth, libraries, items, covers, play, sync, local sessions~~ (done, [ADR 0007](../decisions/0007-app-api.md))
6. ~~Live progress for apps~~ (done)
7. ~~Bookmarks in the web player~~ (done); ~~collections, playlists~~ (done, [ADR 0009](../decisions/0009-lists.md)), ~~live updates for apps~~ (done)
8. ~~Audiobookshelf import: dry run, path mapping, report~~ (done, [ADR 0008](../decisions/0008-import.md)); ~~try backups of older versions~~ (done, back to 2.3.0); ~~bring collections and playlists~~ (done)
9. ~~Transcoding fallback for the web player~~ (done); ~~the same for apps~~ (done, [ADR 0018](../decisions/0018-apps-podcasts-and-conversion.md); try it with real apps)
10. ~~Filesystem watcher~~ (done)
11. ~~Service worker and offline shell~~ (done); ~~books kept in the browser for playing offline~~
    (done, [ADR 0017](../decisions/0017-offline-copies.md); try it in Safari, Firefox and on phones)

## Phase 3: external storage

1. ~~Guarded outbound client (SSRF, redirects)~~ (done; a size limit comes with the first feature that reads whole answers)
2. ~~Encrypted credential storage~~
3. ~~S3 provider, used by libraries~~ (tested against Versity Gateway, since MinIO no longer publishes images; try Amazon S3 and others); ~~WebDAV provider~~ (done, [ADR 0020](../decisions/0020-webdav-and-resting-storage.md), tested with rclone 1.70.3, still to try with Nextcloud, Apache, nginx and a NAS)
4. ~~Disk cache with single-flight and eviction~~; ~~circuit breaker~~
5. ~~Ranged probing of remote media~~
6. ~~Content-provider interface; Gutenberg, Standard Ebooks and LibriVox connectors~~ (done,
   [ADR 0019](../decisions/0019-content-sources.md); try them against the real services)
7. ~~Looking up details on Open Library, choosing field by field~~ (done, [ADR 0015](../decisions/0015-metadata.md)); ~~matching many books at once~~ (done, [ADR 0023](../decisions/0023-matching-many-books.md); try it against the real service); ~~more providers~~ (done: German National Library and
   Library of Congress, [ADR 0049](../decisions/0049-lookup-sources.md); try them against the real
   services. Open: Hardcover, once its terms are read; other national libraries; ISBN searches)
8. PostgreSQL at full parity

## Phase 4: reading

~~OPDS 1.2 and 2.0 catalogues~~ (done, [ADR 0011](../decisions/0011-opds.md)); try it with reading apps.
~~EPUB, PDF and CBZ readers~~ (done, [ADR 0010](../decisions/0010-reading.md)); ~~FB2~~ (done,
[ADR 0027](../decisions/0027-fb2-reading.md)); ~~MOBI and AZW3~~ (done, [ADR 0028](../decisions/0028-mobi-reading.md);
~~HUFF/CDIC compression~~ done, try a book Amazon's tools made); try them in Safari
and on real phones; ~~exchange reading places with apps~~ (PDF, CBZ and EPUB, still to try with mobile clients); ~~CBR~~ (done, [ADR 0029](../decisions/0029-cbr.md)), ~~CB7~~ (done, [ADR 0039](../decisions/0039-cb7.md); try it with
comics from elsewhere), ~~a home page each person arranges, with recommendations~~ (done,
[ADR 0038](../decisions/0038-home-and-recommendations.md); dismissing a suggestion done; open: caching for very large libraries), ~~highlights, notes and bookmarks~~ (done,
[ADR 0034](../decisions/0034-annotations.md); highlighting in PDFs, changes without a connection and a list
across books done; try selecting text on real phones and in Safari and Firefox, and try scanned and large
PDFs), ~~podcasts~~ (done, [ADR 0013](../decisions/0013-podcasts.md); try them with real
feeds; ~~video~~ (done, try it with real feeds and on phones); ~~the app API~~ (done, try it with real apps), ~~converting episodes not downloaded~~ (done, try it with real feeds)), ~~KOReader progress sync~~ (done, [ADR 0021](../decisions/0021-koreader-sync.md); try it on devices),
Kobo sync (left out, see ADR 0021), ~~requests~~ (done, [ADR 0022](../decisions/0022-book-requests.md)),
~~typography, own fonts, continuous scrolling and goals~~ (done,
[ADR 0036](../decisions/0036-reading-comfort-and-goals.md); try scrolling and fonts on real phones and in Safari
and Firefox; ~~WOFF2 fonts~~, ~~a daily reading goal~~ (done; try reading time on real phones; open:
counting reading in the mobile app)),
~~smart collections, statistics, typo-tolerant search~~ (done,
[ADR 0014](../decisions/0014-statistics-and-smart-collections.md); ~~show smart collections to apps~~ (done, read-only)), ~~Calibre libraries~~ (done,
[ADR 0015](../decisions/0015-metadata.md)); try one that Calibre itself made.

## Phase 5: hosting

~~Scheduled database snapshots and retention~~ (done, [setup and restore](../installation/README.md#scheduled-backups)).
~~Encrypted copies to a second folder~~ (done, [setup](../installation/README.md#encrypted-copies-in-a-second-folder)).
~~Encrypted copies uploaded to an S3 bucket or a WebDAV folder~~ (done,
[ADR 0031](../decisions/0031-backup-uploads.md); try WebDAV with Nextcloud and NAS servers. Open:
other services, chunked uploads).

~~Outgoing email: sending to e-readers, notifications, password recovery~~ (done,
[ADR 0041](../decisions/0041-outgoing-email.md); try real mail services, a Kindle and other
e-readers; ~~keeping the queue across restarts~~ (done); ~~seeing bounces~~ (done, try real mailboxes and
providers); ~~translated messages~~ (done, have native speakers read them). Open: a translated web client).

~~API keys for scripts~~ (done, [ADR 0032](../decisions/0032-api-keys.md)). ~~Webhooks~~ (done,
[ADR 0033](../decisions/0033-webhooks.md); try them with real receivers; ~~keeping deliveries across a
restart~~ (done)).

~~Account expiry, a limit on streams and age ratings~~ (done,
[ADR 0037](../decisions/0037-account-limits.md); try the stream limit with real phone apps.
~~Ratings from online sources~~ (done as suggestions, ADR 0049). Open: ratings for podcasts,
accepting many suggestions at once, and keeping stream places across restarts).

Hosting API, quotas, ~~OIDC~~ (done, [ADR 0016](../decisions/0016-passkeys-and-openid-connect.md);
try it with real providers), ~~TOTP~~ (done, [ADR 0012](../decisions/0012-two-factor.md)),
~~Prometheus metrics~~ (done), ~~administrator dashboard~~ (done,
[ADR 0040](../decisions/0040-administrator-dashboard.md); try its readings on Linux, macOS, ARM
and in containers, and the Grafana dashboard in a real Grafana; ~~container limits for
processor and memory~~ (done, try cgroup version 1 on a real host)), ~~passkeys~~ (done, ADR 0016; try them in Safari, on phones and with
security keys), branding, WHMCS module, streaming nodes. One isolated
instance per customer; no shared-database tenancy.

## Phase 6: native applications

~~A Flutter app for Android and iOS: sign in, browse, play, progress and downloads~~ (done,
[ADR 0047](../decisions/0047-mobile-app.md); **run it on real phones first**: sound, lock screen,
long multi-file books, token renewal while playing, downloads, and iOS after a long pause).
~~Android Auto~~ (done, ADR 0047; **try it in the Desktop Head Unit and a car**: starting with the
app closed, covers, voice, the chapter list, what Android 12 and older show). Open:
CarPlay (needs Apple's entitlement), an Android Automotive OS build, limiting which apps may browse
(needs a change in `audio_service`), background downloads, keeping iOS downloads out of backups,
release signing and stores.
~~Listening history, bookmarks, lists and the queue, podcasts, converted audio and reading EPUB, PDF
and comics in the app~~ (done, ADR 0047; **try them on real phones**: converted audio on an iPhone,
episodes, PDF drawing, which needs the native plugin, and large books). Open: highlights and search
in the app's reader and podcasts in the car. ~~WMA files in libraries~~ (done,
[ADR 0018](../decisions/0018-apps-podcasts-and-conversion.md); try WMA from real collections).

## Unscheduled

~~FFmpeg sandboxing~~ (done on Linux, [ADR 0024](../decisions/0024-media-tool-launcher.md); try
it on real kernels and ARM; ~~limit memory and files on Windows~~, done as far as Windows allows), ~~plugin system~~ (done,
[ADR 0044](../decisions/0044-plugins.md). ~~Storage plugins, more actions than scanning, keeping
events across restarts, plugins in looking up many books~~ (done). Try real plugins over https,
and a storage plugin over something slow and large), ~~M4B tools~~ (done,
[ADR 0042](../decisions/0042-audiobook-tools.md); try long real books and remote storage. Deleting made files
and limiting their space: done. ~~Moving saved places when tracks are reordered, two-pass
loudness~~ (done)),
~~read-along~~ (done for EPUB media overlays, [ADR 0048](../decisions/0048-read-along.md); try books
from real producers, Safari, Firefox, real phones and screen readers. Open: pairing a separate
audiobook from a sync file, narration in kept copies and the mobile app, counting it as listening).
