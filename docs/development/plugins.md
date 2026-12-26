# Writing a plugin

A plugin is an HTTP service. Shelfphonic reads its description, an administrator approves what it
asks for, and from then on the server sends it signed requests. It can be written in anything.
[Shelf folder](../../examples/plugins/shelf-folder) is a complete example in one Node file. Why it
works this way is in [ADR 0044](../decisions/0044-plugins.md).

There are two routes, both below the address the administrator enters, which may have a path of
its own:

| Request | Signed | Answer |
| --- | --- | --- |
| `GET <address>/manifest` | No | The description |
| `POST <address>/call` | Yes | Depends on the operation |

Public addresses must use https. Addresses on a private network, or plain http, must be listed in
`SHELFPHONIC_PLUGIN_ALLOW`. Redirects are not followed, and answers must not be compressed.

## The manifest

```json
{
  "manifest": 1,
  "id": "org.example.shelf",
  "name": "Example shelf",
  "version": "1.0.0",
  "description": "What it does, in a sentence or two.",
  "protocols": [1],
  "kinds": ["content", "export"],
  "permissions": ["content.search", "catalog.read"],
  "content": { "contents": "ebooks" },
  "export": { "file_name": "books.csv" },
  "settings": [
    { "key": "token", "label": "Access token", "type": "secret", "required": true }
  ]
}
```

| Field | Rules |
| --- | --- |
| `manifest` | `1` |
| `id` | 3 to 64 of `a-z`, `0-9`, `.` and `-`, starting with a letter or digit. It names the plugin across versions. |
| `name` | Up to 60 characters, without `/ \ : * ? " < > \|`, not starting or ending with a dot or space |
| `version` | Up to 32 of letters, digits, `.`, `-` and `+` |
| `description` | Up to 500 characters |
| `protocols` | The protocol versions you speak. It must include `1`. |
| `kinds`, `permissions` | See below. Each listed once. |
| `settings` | Up to 20 |
| `every_minutes` | Automations only: 15 to 10080 |
| `content.contents` | Content only: `ebooks` or `audiobooks` |
| `export.file_name` | Export only: up to 64 of letters, digits, spaces, `.`, `_`, `-`, starting with a letter or digit, ending in `.csv`, `.tsv`, `.json`, `.txt`, `.xml` or `.opml`. Changing it, or `content.contents`, needs approval again |

The whole manifest is at most 64 KiB. Fields the server does not know are ignored; a kind or
permission it does not know is refused.

### Kinds and permissions

A kind needs its permission, and a permission that none of your kinds uses is refused.

| Kind | Needs | May also have |
| --- | --- | --- |
| `metadata` | `metadata.search` | `metadata.match_many` |
| `storage` | `storage.read` | |
| `content` | `content.search` and `content` | |
| `notifications` | at least one `events.*` | |
| `automation` | at least one of `libraries.scan`, `podcasts.refresh`, `backups.create` | `events.*`, `libraries.read`, `every_minutes` |
| `export` | `catalog.read` and `export` | |
| `import` | `files.import` | |

The events are `events.books.added`, `events.scan.finished`, `events.request.created`,
`events.request.answered` and `events.backup.failed`.

### Settings

Each has a `key` (`a-z` first, then `a-z`, `0-9`, `_`, up to 40), a `label` (up to 80), a `type` and
optionally `required`, `help` (up to 300), `default` and, for a choice, `options` (up to 20).

| `type` | Value |
| --- | --- |
| `text` | A string of one line, up to 2000 characters |
| `secret` | The same. Never shown again once saved, and can't have a default. |
| `number` | A number |
| `boolean` | `true` or `false` |
| `choice` | One of `options` |

The administrator fills them in after approving. Your plugin receives them as `config` with every
request but `ping`, with defaults for what was not set. It is not asked anything else while a
required setting is missing. Don't use settings for the signing secret: the server makes that.

### New versions

The server reads your manifest again when an administrator chooses **Check for changes**. A new
permission or kind turns the plugin off until it is approved again. The `id` must stay the same.
A setting that changes type loses its value.

## Requests

```http
POST /call
content-type: application/json
x-shelfphonic-operation: content.search
x-shelfphonic-delivery: 0193c0f4…
x-shelfphonic-timestamp: 1766577600
x-shelfphonic-signature: sha256=5f8a…
```

```json
{ "protocol": 1, "id": "0193c0f4…", "operation": "content.search",
  "config": { "token": "…" }, "input": { "query": "emma", "page": 0 } }
```

### Checking the signature

The signature is `sha256=` followed by the hex HMAC-SHA-256, keyed with the secret shown at
approval, of the timestamp, a dot and the body exactly as received. Before doing anything:

1. compute it and compare in constant time;
2. refuse a timestamp more than five minutes from your clock;
3. refuse an `id` you have already seen in that time.

```js
import { createHmac, timingSafeEqual } from 'node:crypto';

const expected = 'sha256=' + createHmac('sha256', secret).update(`${timestamp}.${body}`).digest('hex');
const ok = signature.length === expected.length &&
  timingSafeEqual(Buffer.from(signature), Buffer.from(expected));
```

The secret is shown once. An administrator can replace it with **New secret**.

### Answering

Answer with status 200. Anything else is a failure; a body of `{"error": "…"}` is shown to the
person who asked, cut to 200 characters, so put nothing private in it. Statuses 408, 429 and 500 or
more, timeouts and broken connections count as failures that may pass: events are tried again, and
after five in a row the plugin is left alone for a minute, doubling to ten.

You have 15 seconds, or 120 for `export.run`. At most four requests are in hand with you at once.
JSON answers are at most 1 MiB. Fields the server does not know are ignored.

## Operations

### `ping`

Sent by **Send test**, also while the plugin is off or needs settings. `config` and `input` are
empty. Any JSON with status 200 is a pass.

### `metadata.search` and `metadata.cover`

`input`: `{ "title": "Emma", "author": "Jane Austen" }` (`author` may be `null`).

```json
{ "matches": [ { "id": "emma-1815", "title": "Emma", "subtitle": null,
  "authors": ["Jane Austen"], "published_year": 1815, "genres": ["Romance"],
  "description": "…", "has_cover": true } ] }
```

`id` and `title` are required; an id is up to 200 characters. The first eight matches are used.
HTML in a description is reduced to text.

For a match with `has_cover`, `metadata.cover` is sent with `input` `{ "match_id": "emma-1815" }`.
Answer with the picture itself (JPEG, PNG or WebP).

With `metadata.match_many` your plugin can also be chosen under **Look up many books**. The same
two operations are then sent for up to 500 books, one book at a time with a rest between them.
Nothing you return is used until a person has looked at it. Answer 429 or 503 when you want to be
left for a while: the run waits and carries on. A match id is kept until the run is discarded,
so `metadata.cover` may be asked for it much later.

### `storage.stat`, `storage.list` and `storage.read`

A storage plugin holds the files of a library's folder. An administrator names the plugin and a
folder of it, and the server scans, streams and reads books from there as from WebDAV, keeping
[copies on disk](../storage-providers/README.md). Every `input` has `folder`, the one that was
entered (empty for everything), and paths are relative to it, with `/` between names. **Check
both yourself**: refuse `..`, empty names, `\` and anything that leads outside what you mean to
offer, links included.

`storage.stat`, `input` `{ "folder": "books", "path": "Ann/Emma.epub" }`. An empty `path` means
the folder itself.

```json
{ "size": 412000, "modified_ms": 1766577600000 }
```

Answer `{ "folder": true }` for a folder, 404 for what is not there, and 403 for what you won't
give. Never answer 404 because something of yours is down: that says the file is gone.

`storage.list`, `input` `{ "folder": "books", "cursor": null }`: one page of every file below the
folder.

```json
{ "files": [ { "path": "Ann/Emma.epub", "size": 412000, "modified_ms": 1766577600000 } ],
  "unreadable": [ "Bob" ], "cursor": "Ann/Emma.epub" }
```

`cursor` is any string of yours up to 2000 characters, sent back to get the next page; `null` or
none ends the listing. A page is at most 1 MiB. **Name every folder you could not read in
`unreadable`** (`""` for the whole of it), or its books are marked missing. A listing that breaks
off, repeats a cursor, takes over two hours or passes 10,000 pages, a million files or 32 levels
counts as incomplete, and nothing not listed is taken to be gone. Hidden files and folders (a
leading dot) are skipped, and a name that would leave the folder is not used.

`storage.read`, `input` `{ "folder": "books", "path": "Ann/Emma.epub", "start": 0, "end": 4096 }`:
the bytes from `start` up to but not including `end`, or the whole file when both are `null`.
Answer 206 with `content-range: bytes 0-4095/412000`. Answering 200 with the whole file works too,
but the server then keeps a whole copy before it can seek. What you send beyond the length asked
for is dropped, and too little is an error. The four requests at once count until your answer begins, so more
than four bodies can be on their way at the same time.

A scan asks about many files, so sign checking and replay memory must be cheap. While a plugin is
off, unapproved or unreachable, its books are kept and shown as unavailable.

### `content.search`, `content.plan` and `content.file`

`content.search`, `input` `{ "query": "emma", "page": 0 }`. An empty query means: browse.

```json
{ "items": [ { "id": "emma", "title": "Emma", "authors": ["Jane Austen"], "language": "en",
  "detail": "EPUB, 400 KB", "page_url": "https://example.org/emma" } ], "has_more": false }
```

The first 20 items are used. `page_url` is shown as a link only if it is http or https.

`content.plan`, `input` `{ "item_id": "emma" }`: the files that make up the book.

```json
{ "title": "Emma", "authors": ["Jane Austen"], "files": [
  { "name": "Emma.epub", "kind": "epub", "ref": "emma/book" },
  { "name": "cover.jpg", "kind": "jpeg", "ref": "emma/cover", "optional": true } ] }
```

`kind` is `epub` (ebooks), `mp3` (audiobooks) or `jpeg`. There must be at least one file that is
not a picture, and at most 500. The server makes the names safe and sets the extension from
`kind`. Only a picture can be `optional`.

`content.file`, `input` `{ "ref": "emma/book" }`, once for each file: answer with the bytes, and a
`content-length` if you know it. `ref` is yours, up to 500 characters; you are never asked for an
address. The first bytes must match the kind.

Books are subject to the server's limits for [added books](../user-guide.md#adding-free-books),
and to 100 a day from each plugin.

### `event`

`input`:

```json
{ "id": "…", "event": "books.added", "created_at": 1766577600000, "data": { } }
```

`data` is the same as [webhooks](../user-guide.md#webhooks) send: never who asked, notes, error
texts or paths. `input.id` stays the same when the server tries again; the envelope's `id` does not.
Waiting events are kept through a restart, so one can arrive twice if the server stopped before
it noted your answer: use `input.id`. An event is tried three times, is dropped after a day, and
past 100 waiting for one plugin new ones are dropped.

Answer `{}`, or with actions.

### `schedule.run`

For automations, every `every_minutes` and when an administrator chooses **Run now**. With
`libraries.read`, `input` is `{ "libraries": [ { "id": "…", "name": "Books" } ] }`; without it,
`{}`. Without `libraries.read` you need another way to know a library's id, such as a setting; the
data of `books.added` events carries it.

### Actions

The reply to `event` or `schedule.run` may be:

```json
{ "actions": [ { "type": "scan_library", "library_id": "…" },
  { "type": "refresh_podcasts" }, { "type": "create_backup" } ] }
```

| Action | Needs | What happens | How often, for each plugin |
| --- | --- | --- | --- |
| `scan_library` | `libraries.scan` | The library is scanned | Once in ten minutes for each library |
| `refresh_podcasts` | `podcasts.refresh` | Every feed is read again, one at a time, and new episodes are handled as each show is set up | Once an hour |
| `create_backup` | `backups.create` | A database snapshot is taken on the server, named `plugin-…`; old ones of these are removed, never yours or the scheduled ones | Once a day |

At most 20 actions are looked at. The limits are kept through restarts. A plugin is not told the
result and never receives the backup.

### `export.run`

`input`:

```json
{ "books": [ { "title": "Emma", "subtitle": null, "authors": ["Jane Austen"],
  "series": [ { "name": "…", "sequence": 1.0 } ], "published_year": 1815,
  "formats": ["ebook"] } ] }
```

Answer with the file, at most 32 MiB. It is saved as `export.file_name`. Escape what you write: a
title beginning with `=` is a formula to a spreadsheet.

### `import.parse`

`input`: `{ "file_name": "list.csv", "content_base64": "…" }`, a file of at most 1 MiB that an
administrator chose.

```json
{ "name": "Summer reading", "books": [ { "title": "Emma", "authors": ["Jane Austen"] } ] }
```

At most 500 books. The server finds each by title and author among the books here and shows the
result; nothing is changed until the person makes a playlist.

## Running it

Run the plugin as its own user or in its own container, with no access to Shelfphonic's data or
media folders. Listen on `127.0.0.1` or a private network unless it is meant to be public.
