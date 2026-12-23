# Acceptance criteria

Each phase ends with working software, passing automated tests, updated documents, a
verified container, a list of known limits, and measurements where they apply.

## Phase 1

| # | Criterion | Checked by |
|---|---|---|
| 1 | A fresh server can be set up exactly once, even under concurrent attempts | integration |
| 2 | Wrong passwords are limited; a replayed refresh token revokes the session | integration |
| 3 | A user without access to a library gets 404 for its works, covers and files | integration |
| 4 | Scanning reads tags, chapters, EPUB metadata and covers from real files | integration, FFmpeg-generated fixtures |
| 5 | A second scan of an unchanged library probes nothing | integration |
| 6 | Moving a book keeps its id and manual edits | integration |
| 7 | A vanished or empty location never marks books missing | integration |
| 8 | A scan interrupted by restart finishes after restart | integration |
| 9 | Byte ranges are correct, including suffix and unsatisfiable ranges | integration |
| 10 | A backup restores into a working server | integration |
| 11 | Setup, scan, browse, search and edit work in a browser with no serious accessibility violations | end-to-end |
| 12 | The container runs as non-root, reports healthy and persists across restarts | container check |
| 13 | Under 256 MB of memory idle; browse and search measured at 100,000 works | benchmark |

## Phase 2

- At least two third-party clients complete login, browse, stream, seek, offline download
  and progress sync, recorded with versions in the compatibility matrix.
- Late offline progress never replaces newer progress, and an intentional rewind survives.
- An Audiobookshelf import runs as a dry run first and never changes the source. (Met: integration
  tests, and a backup made by Audiobookshelf 3.0.1 compared through the API of both servers.)

## Phase 3

- With remote storage down, browsing works, playback fails clearly, nothing is marked
  missing, and the server recovers by itself.
- Two listeners starting the same uncached file cause one upstream fetch.
