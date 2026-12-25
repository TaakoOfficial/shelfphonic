# 0043: Hosted servers

## Decision

Someone can run Shelfphonic for other people: one server per customer, each with its own
database, files, keys and network. There is no tenant column and no query filtered by
customer, now or later. A mistake in one query can't show one customer another's books,
and a customer can be moved, restored or removed by moving, restoring or removing their
volumes.

The server knows nothing about who hosts it. It gained a small **management API**, off
unless `SHELFPHONIC_MANAGEMENT_TOKEN` is set, and a few limits that only that API can set.
Everything that needs Docker, an inventory or a billing system is outside it, under
[`hosting/`](../../hosting/README.md), and uses only that API.

## The management API

It is under `/management/v1`, on the server's own port.

- **Its own token**, at least 32 characters, compared in constant time. No account, session
  or API key opens it, and it opens nothing else. Without a token every route answers 404.
- **Not in the OpenAPI document**, which describes what the web client and scripts use.
- **The same listener.** A second port would have to be published, firewalled and health
  checked in every deployment. The proxy that `shelfhost` sets up answers 404 for
  `/management` and `/metrics` from outside.

It reports health, version and use; sets limits and branding; suspends and reactivates; and
takes and hands over database backups.

## Limits

They are kept in the database, in the single row of `instance`, so they hold after a restart
and don't need one to change. An administrator sees them, under Activity on the server page,
and has no way to change them.

| Limit | Enforced where |
| --- | --- |
| Accounts | Inside the transaction that creates one: by hand, by sign-in provider, by import |
| Libraries | Inside the transaction that creates one |
| Storage | Scans, uploads, imports, podcast and free book downloads, fonts, audiobook tools |
| Monthly transfer | A layer in front of every route |
| Transfer rate | The same layer, shared by all requests |
| Conversions at once | Where streams are given their places |

**Storage** is the size of the files of books in the libraries, wherever they are kept, with
downloaded episodes, fonts and files the audiobook tools made that no library holds. A file in
two libraries counts once. The database, covers, caches and backups are not counted: they
are the server's, and a customer can't control their size. Past the limit, a scan leaves new
books out and says so. Nothing already there is removed or hidden.

**What counts as sending a file** is decided by what it is not. A successful answer that isn't
JSON, a feed, XML or plain text counts, except covers. A route added later is limited until
someone says otherwise, not the other way round.

## Suspension

Every API answers 403 `instance_suspended`, what is being sent is cut off, and no new
background work starts. Health, metrics, the management API and the two public routes that
say why stay open. Nothing is deleted, and reactivating needs no restart.

## The tooling

`shelfhost` is one Python program using only the standard library. It runs one Compose project
per instance on Docker hosts reached by Docker contexts, keeps the inventory in one SQLite
file, and offers the same operations on the command line and as a small HTTP API. The WHMCS
module calls only that API, so that WHMCS needs neither Docker nor any instance's token.

Kubernetes was not chosen: the server is one process with a local database, and most hosts who
would sell it run a few machines.

A move between nodes stops the source, copies both volumes, starts the copy, and compares the
numbers of accounts, libraries and books before the inventory changes. Until then any failure
removes the copy and starts the original again. The original's volumes stay until removed.

## What this does not do

- A limit is not exact where work runs at the same time: two uploads or downloads begun
  together can each take the last of the storage. The size of a file the audiobook tools are
  about to make is estimated.
- The conversion limit is for conversions for listeners. Audiobook tool jobs have one worker
  of their own.
- A download or audio job already running when a server is suspended finishes.
- The web client's own files are counted as transfer but never refused. Messages on the app
  socket are not counted.
- Branding covers the header, the sign-in page, tab titles, a logo and the accent colour. The
  installed app's name and icon, emails and help texts still say Shelfphonic.
- Limits and suspension are in the database, so restoring an older one brings back the older
  values. Set them again after a restore.
- Nothing here bills anyone or meters for billing beyond the current month's transfer.
