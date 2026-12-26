# 0015: Calibre libraries and looking up details

## Calibre libraries

**Decision.** A folder holding `metadata.db` is a Calibre library. Each book folder below it that
has a `metadata.opf` is one book, one edition for each file, described by that record and its
`cover.jpg`. The database itself is not read, and nothing is ever written there.

**Why the records and not the database.** The `metadata.opf` files are the same package format
EPUBs use, so one parser serves both. Reading `metadata.db` would tie the server to Calibre's
schema, needs a local copy of the file when the library is in a bucket, and can catch it half
written. The cost: Calibre writes the records a little after a change, and columns people defined
themselves (which some use for narrators) are not read.

**What wins.** The record describes the book, ahead of what the files say about themselves, and
may change or clear a field again later. Fields edited in Shelfphonic stay locked as usual. If two
records describe one book, after books are combined here, neither overrides the other.

**Noticing changes.** Editing details in Calibre rewrites the record and not the book's files, so
each edition remembers the size and time of the record and cover it was read with.

`data/`, `.caltrash` and `.calnotes` are left out.

## Looking up details

**Decision.** Open Library is the first provider; [ADR 0049](0049-lookup-sources.md) adds two
library catalogues. An administrator turns it on; until then the
server sends nothing. A person who may edit books searches from a book's edit screen, compares,
and chooses fields. Text goes through the ordinary edit, so what was applied is locked against
scans; a chosen cover is locked too. Looking up many books at once is
[ADR 0023](0023-matching-many-books.md).

**Why Open Library.** It needs no key and its database may be reused. Google Books requires a
key and its terms forbid keeping copies of what it returns. Audnexus republishes what it collects
from Audible, has no search by title, and states no terms for the data. See
[external assumptions](../architecture/external-assumptions.md).

**What is sent.** The title and author as typed into the search, and a `User-Agent` of
`Shelfphonic/version`. No contact address, so the stricter limit of one request a second applies.
Answers are kept in memory for ten minutes.

**Covers go through the server.** The browser never contacts Open Library, which keeps the
content security policy at the app's own origin and keeps readers' addresses to themselves. Open
Library asks public websites to link to its covers; here one cover is fetched at a time, when a
person looks at a match.

**Limits.** All requests use the guarded outbound client, with a size limit, 20 seconds, the
request spacing and a queue of at most five seconds. Redirects are followed only on the same
server or to `openlibrary.org` and `archive.org`, never from HTTPS to HTTP, and each is checked
like the first address. A cover is decoded with the usual image limits and re-encoded before it
is shown or stored.

**Not done.** ISBN, publisher and language belong to one edition, and a search result stands for
all editions of a work, so they are not offered.
