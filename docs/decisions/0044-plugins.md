# 0044. Plugins

## Context

People want sources of details and books, notifications, small automations and import or export
formats that the server will never all have. The server holds accounts, private history, the media
and the keys to remote storage, so whatever extends it must not get any of those by being
installed.

## Decision

**A plugin is a separate service.** The server is given its address, asks it things over HTTP and
never loads or starts its code. Dynamic libraries were ruled out: they need `unsafe`, and they get
everything the process has. WebAssembly in the process was considered. It would isolate well, but
it adds a large runtime and an interface to design and keep stable, and most useful plugins need
the network anyway, which would have to be handed back to them call by call. HTTP is what webhooks
already speak, any language can do it, and the boundary is one that can be read on the wire.

The price: whoever runs a plugin has to run a service, and isolating that service (its own user or
container, no mount of the media or data folder) is their job. The server limits only what it
spends and reveals.

**Kinds**: metadata, content, notifications, automation, import, export and storage.

**Storage** was left out at first, since `rclone serve` can already offer much as WebDAV or S3.
It is now one more `StorageProvider` behind the same circuit breaker and disk cache as WebDAV
([ADR 0020](0020-webdav-and-resting-storage.md)), so scanning, playback and FFprobe needed nothing
new. Three operations: `storage.stat`, `storage.list` (paged) and `storage.read` (ranged). Nothing
is written. Listing errs towards "unknown": anything not listed whole is reported unreadable, and a
missing file is believed only while the folder itself still answers. A plugin that is off or has
lost approval is an outage, not an empty folder, and one that holds a library can't be removed.
Requests are one call each with the usual signing; a scan of many files means many calls, which is
the price of keeping one protocol.

**Installing.** An administrator adds an address. The server reads `<address>/manifest`, checks it
and stores it; nothing is sent to the plugin. The manifest names the form it is written in and the
protocol versions it speaks, and one the server can't speak is refused, at adding, at every
re-reading and after a server upgrade. Approval is given to the exact description that was shown,
by its digest, and grants all of its permissions or none. It makes the signing secret, shown once.
The description is read again only when an administrator asks. One that asks for a new permission
or kind loses its approval until it is given again; a different plugin id is refused; a stored
setting whose type changed is dropped, so that a secret is never shown because a new description
calls it text.

**Actions** beyond a scan are those that are safe to repeat, bounded by something that already
exists and undoable or harmless: reading the podcast feeds again (the queue that reads them one at
a time, which then does what each show is already set to do) and taking a database snapshot (under
its own name and retention, so it can't push out anyone else's). Left out: forgetting missing
books, deleting and account changes (destructive), looking up many books (the run belongs to a
person who reviews it) and downloads (content plugins have a permission-checked way already).

**Events** are written to `plugin_deliveries` before anything is sent, as webhooks are, so a
restart loses none; delivery is at least once. The limits on actions are kept in `plugin_actions`.

**Permissions** are a closed list, and each names data or an action. A kind must ask for what it
uses and may ask for nothing else. There is no permission for paths, files of the library, accounts,
people's reading or listening, credentials or the database. Every request to a plugin goes through
one function that checks approval, the permission and the settings at that moment.

**The wire.** `POST <address>/call` with a small JSON envelope, signed as webhooks are
([ADR 0033](0033-webhooks.md)). Calls use the guarded outbound client with its own list,
`SHELFPHONIC_PLUGIN_ALLOW`: public addresses over https, listed networks over https or http, no
redirects, no proxy. The address, the secret and all settings are sealed with `secrets.key`.
The protocol is in [the author guide](../development/plugins.md).

**What answers can do.** Everything a plugin returns is treated as hostile and goes through the
same paths as other outside data:

- Metadata matches are compared and applied by a person through the ordinary edit. Covers are
  decoded and re-encoded. In "look up many books" ([ADR 0023](0023-matching-many-books.md)) they
  need `metadata.match_many`, its own permission because it sends far more than one search, and
  are never applied as certain: a plugin decides what it returns, so the rule could be satisfied
  by copying the question.
- A content plugin is one more [content source](0019-content-sources.md), with its queue, limits,
  folders and permission. It serves the files itself; the server fetches no address it names, builds
  the file names and the extensions, and checks the first bytes.
- An automation can ask for a scan (once in ten minutes for each library), for the podcast feeds
  (once an hour) and for a snapshot (once a day). Each needs its own permission and is in the
  audit log.
- An export is downloaded as an attachment. An import writes nothing: the person sees which books
  are here and makes a playlist through the ordinary API.

**Limits.** 20 plugins; four requests at once to each; 15 seconds a request, 120 for an export;
64 KiB of manifest, 1 MiB of JSON answer, 32 MiB of export, 1 MiB of import file and 500 books in
it; 50,000 books exported. After five failures in a row that might pass, a plugin is left alone for
a minute, doubling to ten. Events wait in a queue of 100 for each plugin and are tried three times,
as webhooks are.

**Who.** Administrators manage plugins, export, import and run them. API keys can't reach
`/plugins`. People use metadata and content plugins with the permissions that already cover
looking up details and adding books.

## Consequences

A plugin sees whatever its permissions cover and can send it anywhere; approval is trust in its
author and in whoever runs it. The rest after failures is in memory and resets on restart.
Further actions are added as permissions of their own when there is a use for them. An error
message a plugin sends is shown, cut to 200 characters, to whoever made the request. Changing the
protocol means a new version beside version 1.
