# API

## Native API: `/api/v1`

The OpenAPI document is generated from the handlers: `GET /api/v1/openapi.json`, or
`shelfphonic openapi`. The web client's types are generated from it, and CI fails if the
two drift.

**Authentication.** Send `Authorization: Bearer <access token>`. Access tokens last
15 minutes; exchange the refresh token at `POST /api/v1/auth/refresh`. Each refresh
token works once. Browsers receive theirs in an HttpOnly cookie. Other clients pass
`"token_delivery": "body"` when logging in. A cookie can authenticate only `GET` and
`HEAD` requests, so that `<img>` and `<audio>` work.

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
new request. It answers 503 `busy` while the server is converting as much as it may.

**Listening history.** `GET /api/v1/listening` gives the time per day and the latest sessions.
A player reports a stretch of listening with `PUT /api/v1/listening/{id}`, choosing the id and
sending the totals so far, so that sending it twice changes nothing. It does not save a position.

**Bookmarks.** `GET /api/v1/editions/{id}/bookmarks`, and `PUT` or `DELETE` on
`…/bookmarks/{seconds}`. There is one to each second of a recording.

**Lists.** `/api/v1/lists` holds collections and playlists; `kind` and `library` filter it. An
entry is an edition id. To reorder, `PATCH` the list with all its `edition_ids` in the new order.

**Importing.** `POST /api/v1/imports/audiobookshelf` takes the backup file as the request body and
answers with a report of a trial run. Change who receives what with `…/{id}/preview`, and import
with `…/{id}/apply`. For administrators.

**Versioning.** Within `v1`, fields and endpoints may be added, never removed or
repurposed. Until 1.0.0 of the server, breaking changes are possible and are listed in
the changelog.

## Audiobookshelf-compatible API

Experimental, at the addresses Audiobookshelf uses, outside `/api/v1`. It is not in the OpenAPI
document. See [abs-compatibility](../abs-compatibility/README.md).
