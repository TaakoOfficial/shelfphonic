# 0037. Account expiry, a limit on streams and age ratings

## Context

Accounts could be limited to libraries, and turned off by hand. A household or a small host also
needs an account that ends by itself, one that can play only so many things at once, and one for a
child that doesn't show books meant for adults.

## Decision

All three are set by an administrator for each account, and none is set unless they set it.

**Expiry.** A time after which the account is as good as turned off. "May this account act" is
defined once, as the `usable_accounts` view, and every way in asks it on every request: password,
session, refresh, API key, app password (OPDS), KOReader, passkey, the sign-in provider and the
apps' routes. Nothing is revoked, so moving the date brings the sign-ins back. An administrator who
will expire does not count as the one who must remain, so the server can't be left with none.

**Streams.** Each thing playing on a signed-in device holds a place. Audio is sent only to a holder,
and a response is cut off when its place is taken. A place that is paused, or unheard of for two
minutes, may be taken. The web player says what it is playing every 30 seconds; apps are counted
through the sessions they open and report. Places are kept in memory. The limit applies to
administrators too, if set.

Counting requests alone would not work: a browser fetches a file in pieces and buffers far ahead, so
no request is open for as long as something is heard.

**Age ratings.** A book has an age from 0 to 18, or none. It is read where a file really says so:
`schema:typicalAgeRange` in an EPUB or Calibre's OPF, `AgeRating` in a comic's `ComicInfo.xml`, and
the explicit flag of audio tags (taken as 18). The strictest of a book's files wins. It can be
edited by hand, which locks it against scans like other fields. Combining books keeps the highest.

An account may have a highest age. Books above it are left out by the same condition that limits
libraries (`push_scope`), so every page, list, search, count, cover, file, catalogue and app route
follows it, and a book asked for by its address is not found. Whether unrated books are shown is a
choice on the account, and they are **hidden unless chosen**: most books have no rating, and a
limit that let them through would not limit much. Administrators are not limited. A limited account
can't set or unlock a rating, even with permission to edit books.

## What this does not do

Streams:

- Downloads and offline copies are not streams. *Download files* is what allows them, and an account
  with it can fetch audio through the download routes without holding a place. A limit means
  something only with that permission off.
- Audio already received goes on playing. A modified client could fetch a file, then the next, and
  keep what it has.
- One sign-in playing the same thing on two devices counts once, and so do all API keys, which are
  not sign-ins.
- Reading ebooks and comics is not counted.
- A restart forgets who is playing. A limit newly set applies from the next request.

Ratings:

- Podcasts have no age rating and are not affected.
- Ages from online sources are only suggestions for an administrator, and of files only MOBI and
  AZW3 were added, for their adults-only mark ([ADR 0049](0049-lookup-sources.md)). Books already in
  a library stay unrated until a scan reads their files again, or someone rates them.
- The names and descriptions of collections stay visible when all their books are hidden.

Expiry:

- A response already being sent is finished.
