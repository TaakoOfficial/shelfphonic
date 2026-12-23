# Audiobookshelf compatibility

**Status: designed, not implemented.** No client works with Shelfphonic today. The
matrix is empty until a client passes an integration test.

| Application | Version | Auth | Streaming | Offline | Progress sync | Limitations |
|---|---|---|---|---|---|---|
| _none tested_ | | | | | | |

## Sources

- <https://api.audiobookshelf.org/>. Describes itself as out of date and no longer
  maintained. Covers the legacy token only.
- [Discussion 4460](https://github.com/advplyr/audiobookshelf/discussions/4460): the
  JWT flow introduced in 2.26.0.
- Observed traffic between real clients and a real server. Still to be captured.

The layer is written from documentation and observed behaviour, not from
Audiobookshelf's source code.

## Contract to implement

| Area | Routes | Notes |
|---|---|---|
| Handshake | `GET /ping`, `/status`, `/healthcheck` | `{"success":true}`; `isInit`, `language` |
| Auth | `POST /login`, `/auth/refresh`, `/logout`, `POST /api/authorize` | `x-return-tokens: true` puts `refreshToken` in the body; `x-refresh-token` supplies it |
| Libraries | `GET /api/libraries`, `/:id`, `/:id/items`, `/:id/series`, `/:id/personalized`, `/:id/search` | `filter=group.<url-encoded base64>`; zero-based `page`; `limit=0` means everything |
| Items | `GET /api/items/:id?expanded=1`, `/:id/cover` | minified and expanded shapes |
| Playback | `POST /api/items/:id/play`, `/api/session/:id/sync`, `/close`, `/api/session/local`, `/local-all` | `timeListened` is a delta; local sessions carry client UUIDs, which makes them idempotent |
| Progress | `GET/PATCH/DELETE /api/me/progress/:id`, `PATCH /api/me/progress/batch/update` | |
| Bookmarks | `POST/PATCH /api/me/item/:id/bookmark`, `DELETE .../:time` | keyed by integer seconds |
| Events | Socket.IO; client emits `auth` with a token | server answers `init` or `invalid_token` |

An ABS *library item* is one book with audio and optionally an ebook. A Shelfphonic
work may hold several editions. The layer will therefore expose one item per audiobook
edition, attach the work's ebook to it, and expose works with only ebooks as one item.
The item id is the edition id, so progress stays tied to one recording.

## Open questions, to settle by capture before coding

1. Do current clients still require the legacy non-expiring `user.token`? If so it must
   be a revocable, per-device token here, never a permanent one.
2. Do clients put a JWT in `?token=` for covers and audio? URLs leak into proxy logs, so
   this would be limited to media routes and redacted from ours.
3. Which server version must `/status` report for clients to enable the JWT flow?
4. Which Socket.IO protocol revision do the target clients speak?
