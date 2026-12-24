# 0021: KOReader progress sync, and no Kobo sync

## KOReader

**Decision.** KOReader's progress sync works against `/kosync`. The protocol was written from the
client KOReader publishes (`plugins/kosync.koplugin`, and `util.partialMD5` for identifying files)
and the documentation and routes of its sync server. It keeps and returns places and nothing
else.

| Request | Answer |
|---|---|
| `GET /kosync/users/auth` | 200 if the headers are right, 401 if not |
| `PUT /kosync/syncs/progress` | keeps a place; returns the document and a time |
| `GET /kosync/syncs/progress/{document}` | the newest place, or `{}` |
| `POST /kosync/users/create` | always refused (402), saying where to make a password |

**Passwords.** KOReader sends the username and the MD5 of what was typed, with every request. That
digest is as good as the password, so it is never the account's: it is an
[app password](0011-opds.md) made for KOReader, which opens this and nothing else. A catalogue
password doesn't open it either. A BLAKE3 hash of the digest is stored. The password is 16
characters (80 bits) with no dashes, since it must be typed exactly. It needs no *Download files*
permission, as reading in the browser doesn't. Without one, every request is refused: that is how
the feature is off until someone sets it up. Revoking it, a new account password, turning on
two-step sign-in and an administrator's reset all remove it.

**Which book.** KOReader names a document by an MD5 of samples of the file, or of the file's name
if so configured. The server works both out for every ebook, in the background, once any KOReader
password exists. A content match counts for every identical copy the person may see. A name counts
only if it means a single book. A document that matches nothing is kept too, so that two devices
can sync a book the server doesn't have; it is linked when such a book appears. At most 5000 are
kept for each person.

**What a place means.**

| Book | KOReader to web | Web to KOReader |
|---|---|---|
| PDF, CBZ | the same page | the same page |
| EPUB | the same chapter, and a point estimated from how far through the book | how far through the book only |
| FB2 | how far through the book only | how far through the book only |
| MOBI, AZW3 and others | not shown: the web reader can't open them | - |

KOReader's EPUB position is a path into the document tree its engine builds. Only its
`DocFragment` number, the chapter, is used. Turning the rest into a character in the web reader's
page, or the reverse, would be guesswork that looks exact. The two also measure "how far" in
different ways (KOReader by its pages, the web reader by chapter sizes), so a place can land some
pages off. A comic whose pages sort differently on the two sides would be off by those pages.

**Newest action wins** ([ADR 0006](0006-progress.md)), with one limit: the protocol sends no time,
so a report counts from when it arrives. KOReader also sends the place when a book is closed and
when it comes back online, read or not. So a device repeating exactly what it last said is not
taken as news. What remains: a place read offline and sent late replaces one reached elsewhere in
the meantime.

**Limits.** Wrong passwords are limited like app password failures. An account may make 120
requests a minute. Bodies are 16 KiB at most, and each field has its own limit.

**Not verified.** No KOReader device or emulator has been run against this. It is tested by
requests built the way the client's source builds them.

## Kobo

**Decision.** Kobo's own sync is not implemented.

A Kobo e-reader syncs with Kobo's store service. Self-hosted servers that offer "Kobo sync" work
by editing a configuration file on the device so that it talks to them in the store's place,
answering with an imitation of the store's API.

- Kobo publishes no description of that API that we could find. What exists was worked out by
  observing it, and there is nothing to test against but a real device, which we don't have.
- The e-reader licence agreement on Kobo's download site forbids modifying or reverse engineering
  the device or its software, and tampering with their functions. The copy found looks like an old
  draft. Kobo's current terms could not be retrieved (the site refused the request), so we can't
  say they allow this.

Building it would mean imitating Kobo's service on an unpublished protocol, untested, under terms
we could not check. Kobo owners can still copy books to the device by USB. This can be revisited
if Kobo documents a way for other servers to take part.
