# API

## Native API: `/api/v1`

The OpenAPI document is generated from the handlers: `GET /api/v1/openapi.json`, or
`shelfphonic openapi`. The web client's types are generated from it, and CI fails if the
two drift.

**Authentication.** Send `Authorization: Bearer <access token>`. Access tokens last
15 minutes; exchange the refresh token at `POST /api/v1/auth/refresh`. Each refresh
token works once. Browsers receive theirs in an HttpOnly cookie. Other clients pass
`"token_delivery": "body"` when logging in. The answer then also holds
`server_proof`, with which an app without HTTPS can check through `POST /api/v1/auth/prove`
that it is still talking to the same server before it sends a token. A cookie can authenticate only `GET` and
`HEAD` requests, so that `<img>` and `<audio>` work.

**API keys.** A script sends `Authorization: Bearer shp_…` instead, a
[key](../user-guide.md#api-keys) its owner made. It reaches `…/auth/me` and the parts for the
library, podcasts, lists, listening, requests, content, matching, scans and statistics, with its
owner's permissions. Everything about accounts and signing in, `…/imports`, `…/webhooks`, `…/plugins`, `…/email` and `…/ereaders` answer
403 `api_key_not_allowed`, and a read-only key answers 403 `api_key_read_only` to anything but
`GET` and `HEAD`. An unknown, expired or revoked key answers 401. Keys are made and revoked at
`/api/v1/auth/api-keys` by a signed-in person.

**Webhooks.** `/api/v1/webhooks` manages them, for administrators; the
[guide](../user-guide.md#webhooks) describes what is sent.

**Plugins.** `/api/v1/plugins` manages [plugins](../user-guide.md#plugins), for administrators:
`POST` with an `address` reads one, `…/{id}/approve` takes the `digest` of the description that was
read and answers with the signing secret, once; `…/settings`, `…/refresh`, `…/secret`, `…/test`,
`…/run`, `…/export` and `…/import` do what their names say. `GET /api/v1/metadata/plugins` and
`GET /api/v1/works/{id}/plugin-matches` look up details with one, and content plugins appear among
the content sources as `plugin:<id>`. This is not what a plugin itself implements: that is in the
[author guide](../development/plugins.md).

**Two-step sign-in.** For an account that has it, `POST /api/v1/auth/login` answers 401
`code_required` to a right password; send it again with `code`, an authenticator or recovery
code. 401 `wrong_code` and 429 `too_many_codes` say why one was refused. The routes under
`/api/v1/auth/two-factor` set it up and turn it off.

**Errors** always look like this, and `code` is stable:

```json
{ "error": { "code": "library_not_found", "message": "That library does not exist." } }
```

Something the caller may not see answers 404, not 403, so ids cannot be probed.

**Listening progress.** `PUT /api/v1/editions/{id}/progress` with `position_ms`. When sending a
position that was kept while offline, add `age_ms`: how long ago it was heard. The answer is what
the server holds afterwards, which may be a newer position from another device. Play files through
`/api/v1/files/{id}/stream`. A player that can't decode a file asks for
`…/{id}/converted?start_ms=` instead: MP3 from that point, without byte ranges, so seeking means a
new request. It answers 503 `busy` while the server is converting as much as it may. A player
that needs to seek asks for `…/{id}/hls/output.m3u8` instead: an HLS playlist of short segments
beside it, each needing the same token. `…/episodes/{id}/hls/output.m3u8` does the same for an
episode the server has a copy of, and answers 404 `not_on_server` otherwise.

**Streams.** An account may be limited to a number of things playing at once, and then audio is
refused with 409 `stream_limit` when all places are taken. A player keeps its place with
`PUT /api/v1/streams/{id}` and `{"playing": true}`, where `id` is the edition or episode, about
every 30 seconds; `false` says it is paused, so the place may be taken; `DELETE` gives it up. To
save a copy of an episode, ask for `…/episodes/{id}/stream?keep=true`, which needs the download
permission and holds no place.

**Listening history.** `GET /api/v1/listening` gives the time per day and the latest sessions.
A player reports a stretch of listening with `PUT /api/v1/listening/{id}`, choosing the id and
sending the totals so far, so that sending it twice changes nothing. It does not save a position.

**Reading.** `GET /api/v1/editions/{id}/book` says what an ebook or comic is made of. An EPUB's
parts come from `…/book/resource?path=`, a comic's pages from `…/book/pages/{page}` counted from 1,
and a PDF from `…/book/file`, with byte ranges. MOBI, AZW3 and FB2 books are given out as an EPUB is,
with `format` set to `epub` and parts the server makes from them. These need access to the library, not the download
permission. `GET`, `PUT` and `DELETE` on `…/editions/{id}/reading` hold the place, with `age_ms` as
for listening.

**Bookmarks.** `GET /api/v1/editions/{id}/bookmarks`, and `PUT` or `DELETE` on
`…/bookmarks/{seconds}`. There is one to each second of a recording. For a change made a while
ago, send `age_ms` and, for a rename, `base` (the old name); a delete can name what it saw with
`seen`.

**Highlights and notes.** `…/editions/{id}/annotations` lists and adds them; `…/{annotation}`
changes and removes. `GET /api/v1/annotations` searches them across books. To send changes made
offline, choose the `id` when adding, send `base_note` with a new `note`, and `seen` (the
`updated_at` last seen) when deleting. See [ADR 0034](../decisions/0034-annotations.md).

**Lists.** `/api/v1/lists` holds collections and playlists; `kind` and `library` filter it. An
entry is an edition id. To reorder, `PATCH` the list with all its `edition_ids` in the new order.

**Podcasts.** `/api/v1/podcasts` lists and, with the permission to add podcasts, adds them;
`…/{id}` gives 50 episodes to a page. Play through `/api/v1/episodes/{id}/stream`, with byte
ranges. `…/episodes/{id}/progress` works like the one for books, and a player reports listening with
`PUT /api/v1/podcast-listening/{id}`. `…/podcasts/opml` exports and imports.

**Importing.** `POST /api/v1/imports/audiobookshelf` takes the backup file as the request body and
answers with a report of a trial run. Change who receives what with `…/{id}/preview`, and import
with `…/{id}/apply`. For administrators.

**Versioning.** Within `v1`, fields and endpoints may be added, never removed or
repurposed. Until 1.0.0 of the server, breaking changes are possible and are listed in
the changelog.

## Management API: `/management/v1`

For whoever hosts the server, and not part of the OpenAPI document. It answers 404 until
`SHELFPHONIC_MANAGEMENT_TOKEN` is set, and then wants `Authorization: Bearer <that value>`.
Keep it off the public internet.

| Request | What it does |
| --- | --- |
| `GET /status` | `version`, `uptime_seconds`, `healthy`, `suspension`, `checks`, `usage` and `limits` |
| `GET /limits`, `PUT /limits` | `max_users`, `max_libraries`, `max_storage_bytes`, `monthly_transfer_bytes`, `max_bytes_per_second` (16384 or more), `max_conversions`. `PUT` replaces all: one left out or `null` is no limit. |
| `POST /suspend` `{"message"?}`, `POST /reactivate` | Stop and resume serving |
| `GET /branding`, `PUT /branding` | `name`, `accent_color` (`#rrggbb`), `support_url` (`https`, `http` or `mailto`). `PUT` replaces all three. |
| `PUT /branding/logo`, `DELETE /branding/logo` | The body is a PNG or JPEG of at most 256 KiB |
| `GET /backups`, `POST /backups` | List database snapshots, or take one now |
| `GET /backups/{name}` | Download one. It holds every account. |

The server's users meet these as `403 instance_suspended`, `403 transfer_limit`,
`409 user_limit`, `409 library_limit` and `409 storage_limit`. `GET /api/v1/instance` needs no
sign-in and gives the branding and whether it is suspended or out of transfer;
`GET /api/v1/dashboard/limits` gives administrators the limits and use.

## Streaming nodes: `/node/v1`

Only for [streaming nodes](../decisions/0046-streaming-nodes.md), which are the same program as
the server and the same version. It answers `404` unless `SHELFPHONIC_NODES` is set, and takes
only a node's token. It is not a stable interface.

| Request | What it does |
| --- | --- |
| `POST /node/v1/heartbeat` | The node says what it can serve; the answer carries its signing keys |
| `POST /node/v1/open` | Whether one signed address may be served now, and which file it is |
| `POST /node/v1/report` | How much has been sent; the answer names what to cut off |

When nodes are configured, `GET` on the file stream, converted stream and audio track addresses
may answer `307` to a node. Send `?direct=true` to the file or converted stream to have the
server send it itself. A request with an `Authorization` header is never redirected.
Administrators can replace the signing keys, ending every address in use, with
`POST /api/v1/dashboard/nodes/keys`.

## OPDS catalogue

For e-reader apps: OPDS 1.2 (Atom) at `/opds` and OPDS 2.0 (JSON) at `/opds/v2`, both outside
`/api/v1` and not in the OpenAPI document. They take
HTTP Basic with a username and an app password, which people make under Settings or at
`/api/v1/auth/app-passwords`. See [ADR 0011](../decisions/0011-opds.md).

## Audiobookshelf-compatible API

Experimental, at the addresses Audiobookshelf uses, outside `/api/v1`. It is not in the OpenAPI
document. See [abs-compatibility](../abs-compatibility/README.md).
