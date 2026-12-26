# 0047. The mobile app

## Context

Phase 6 asks for Android and iOS apps with offline use. Audiobookshelf apps reach the server
through an experimental compatibility layer, which can't offer what only the native API has.
The first step is to add a server, sign in, browse, play, keep progress in step and keep books
for use without a connection.

## Decision

**One Flutter codebase** in `mobile/`, for both systems. Sound is made by ExoPlayer and
AVPlayer through `just_audio`, with `audio_service` for background playback and the lock screen.
The playback rules are plain Dart behind a small interface, so they are tested without a phone.

**Signing in** uses the native API's own sessions ([ADR 0003](0003-sessions-and-tokens.md)) with
`token_delivery: body`, including the two-step code. The refresh token is kept in the Keychain or
in storage encrypted with a Keystore key, and signing out revokes it. If the server can't be
reached then, the token is kept only to revoke it on a later start. API keys were not chosen:
they are made by hand, can't end themselves and can't reach `…/auth`. App passwords only open
OPDS.

**HTTPS.** Plain HTTP is refused, except to an address that looks like a home network (private
or link-local IP, `.local`, `.home.arpa`, a name without a dot), and there only after a warning
is accepted. Certificates the phone doesn't trust are refused.

**Without HTTPS the server is checked before any token is sent.** A home address such as
`192.168.1.10` or `nas` is someone else's machine on another network, and the phone keeps trying
it there. Signing in with `token_delivery: body` therefore also gives a key for that session:
HMAC-SHA256 of the session's id with the server's own signing key, so nothing is stored. Before
every request that carries a token over plain HTTP, the app sends a random nonce to
`POST /auth/prove` and requires its HMAC with that key; queued revocations do the same. The key
answers for the server even after the session has ended. A 401 over plain HTTP is not taken as
final, since anyone on the way could have written it: the app says so, keeps the sign-in and the
copies, and offers **Sign in again**. A server without the route can't be used over plain HTTP.

This is not a substitute for HTTPS. Whoever watched the sign-in has the password, the token and
the key. Someone who can reach the real server while posing as it (on the same network, or
because it is also public) can pass the challenge on to it, and then read what follows. The
network can also change between the check and the request after it.

**Redirects are never followed.** Every request carries `Authorization`, which the server never
redirects ([ADR 0046](0046-streaming-nodes.md)), so a redirect comes from something else, and the
token must not follow it. A streaming node therefore never serves the app.

**Audio goes through a loopback proxy.** The players can't renew a token, and `just_audio`'s own
way of adding headers buffers without limit and follows redirects. The app listens on
`127.0.0.1`, under a random path, and asks the server with a current token, passing bytes on only
as fast as the player takes them. Android and iOS are told to allow plain HTTP to this address.

**Progress** follows [ADR 0006](0006-progress.md). Positions are written to the phone before they
are sent, and sent with their age. The server's answer replaces what the phone holds. A position
is only reported after something was heard or chosen, so opening a book changes nothing. If the
phone's clock has gone back since, the age can't be known and the report is sent as very old.

**Downloads** follow [ADR 0017](0017-offline-copies.md): they need *Download files*, resume by
byte range with `If-Range`, and are removed on signing out, when another account signs in, and
when the server says the account may no longer have them. One thing differs: when the server ends
a sign-in, the copies stay on the phone, unreachable until the same account signs in again, so
that a month without a connection doesn't cost the books.

An account's folder is named for its user id alone, which is random and the same by whatever
address the server is reached, so signing in by another address keeps the books and unsent
progress.

The server changes made for the app are the proof of who it is, above, its name in the listening
history and the two conversion routes below.

**Playback service.** On Android it stays in the foreground while paused, because Android 12 and
later don't let an app in the background start it again, as resuming after a call would. The
notification can therefore be swiped away (`audio_service` allows no other combination).

## Android Auto

**The car reads the same service as the lock screen.** `audio_service`'s media browser service was
already exported; `automotive_app_desc.xml` now offers it to Android Auto. The tree has three
folders, **Continue**, **Downloaded** and **Library**. A car can't page, so more than 50 books are
split into numbered ranges, and ranges into ranges. Search, "play *title*" and a chapter list (the
media session's queue, at most 100 chapters around the current one) are there too. In a book without
chapters, the next and previous buttons skip 30 seconds on and 15 back.

**A car may start the app with no screen.** The service then runs `main()` in a new Flutter engine,
which the app's screen joins if it is opened. Nothing on that path waits for a screen, and a car
that asks before the saved sign-in is opened waits for it.

**Any app on the phone can browse the service, so it lists nothing until asked to.** Android passes
the caller's name to `onGetRoot`, but `audio_service` 0.18.19 ignores it, hands every caller the
same root, and never passes it to Dart. The service can't be replaced by a subclass that checks,
since the plugin names its own class where it connects and where it goes to the foreground. So
there is no list of known callers. Instead **Account, Android Auto** is off until the person turns
it on, for that account alone, and signing out turns it off.

- *Off*, or signed out: a caller gets one sentence saying what to do on the phone. It can't list,
  search or start a book.
- *On*: any app on the phone can read the library names, the titles and authors of the account's
  audiobooks and the covers of those it is shown, see which were started or downloaded, search them
  and start them.
- *Either way*, as before this: an app that connects can see the title, author, cover and position
  of what is already playing, and pause, seek or stop it, much as apps with notification access
  can. Chapter titles are added only while the switch is on.

No caller is given a token, the server's address, the username or the loopback proxy's address,
and the words shown for an error never name the server. Identifiers that come back are checked as
those from the server are.

**Covers are copies.** The car is another app: it can't read this app's files, and an address on
the server or on the proxy would need a secret in it. `CarArtProvider` serves `content://`
addresses, read-only, from one folder that holds only covers copied there while the switch is on.
Their names are hashes of random identifiers, so only a caller that was told one can ask for it.
The folder is emptied when the switch is turned off, on signing out and when the sign-in ends. It
is exported without a permission, because which app of which car will ask can't be known.

**CarPlay is not done.** An app needs Apple's CarPlay audio entitlement, which this project does not
have, and `audio_service` would need a CarPlay scene written for it.

## Listening time, bookmarks, lists, the queue and what plays next

Time is counted by the phone's clock while something is heard, kept in stretches of running totals
and sent to `…/listening` and `…/podcast-listening`. A stretch has an id the app makes, and a
report carries totals, so sending one again changes nothing. The server names these reports
"Shelfphonic mobile" with the system, from the app's `User-Agent`.

Bookmarks and lists are the server's, and changing them needs a connection. The play queue is kept
on the phone for one account, as the web player keeps its own in the browser. What plays when
something ends follows [ADR 0035](0035-continuous-listening.md): the queue, the rest of the list,
then the next of the series after ten seconds' notice. Stepping back after a pause follows it too.

## Podcasts

An episode's length from its feed is often wrong, so the player's own measurement replaces it and
only a measured length is reported. An episode that "ends" more than five seconds short of that
was cut off on the way, and is not marked as played. Show notes are drawn as plain text. The car
is not offered podcasts.

## Audio the phone can't play

WMA on both systems, and OGG, Opus and WebM on iOS, are asked for converted. `/files/{id}/converted`
has no byte ranges, which AVPlayer needs, so there are two new routes, `…/files/{id}/hls/{name}` and
`…/episodes/{id}/hls/{name}`: the playlist of short segments the compatibility layer already made,
for a signed-in client. An older server converts an episode only when it has its own copy. The app
asks for the playlist before loading, so that it can say why nothing plays (converting is off, the
publisher's file can't be converted, or an older server). Such a file is not offered for download, since the copy could not be
played. The server says which files no player has, WMA so far, with
`needs_conversion` on each file of a book ([ADR 0018](0018-apps-podcasts-and-conversion.md)).

## Reading

**No web view.** A chapter of an EPUB is a hostile web page. The app parses it as data (`xml`, or
`html` for one that is not well-formed) and draws an allow-list of elements as ordinary widgets.
No script, style sheet or font from a book is run or loaded, so a book has no way to reach the
network, the token or the phone's files. A picture's address is resolved inside the book and only
ever sent to the server as the name of a part; anything with a scheme or `//` is dropped. Links
lead only to other places in the book. Pictures are limited in number and decoded no larger than a
screen. The price is that the book's own typography is lost: no publisher styles, fonts, tables as
tables, SVG drawings or right-to-left page order in EPUB.

Places are written as the web reader writes them, `chapter:offset` in characters of the same text,
with the same rules for which is newest as listening places. One
difference: a book opened when the server could not be asked (no connection, or no answer within
four seconds) does not write over a place the server has moved to meanwhile. The person is asked
which to carry on from. Downloading a book fetches the place in it.

A chapter is parsed on another isolate with a time limit, and one not well-formed is refused if it
has too many elements or leaves too many open, since `html` slows with the square of that. A
picture claiming more than 50 million pixels is not decoded.

**PDF** is drawn by the phone's own renderer through `pdfx` (MIT); links in it are not followed.
**Comics** come from the server a page at a time.

A downloaded ebook holds the same parts the reader asks for online. It needs *Download files* like
audio does, though the server does not require that of the parts themselves.

## What is not done

- CarPlay, and podcasts in Android Auto.
- Highlights, ebook bookmarks, search within a book, fonts and reading themes.
- Falling back to conversion when a format that should play fails to.
- Android Auto has not been tried in a car or with the Desktop Head Unit. Cars with Android
  Automotive OS built in would need a build of their own.
- Skip buttons of 15 and 30 seconds in the car on Android 12 and older: there `audio_service` sends
  them as standard actions, which Android Auto likely draws no buttons for.
- Downloads run only while the app does; a system that suspends it pauses them.
- Passkeys and signing in with a provider. An account without a password can't use the app.
- Release signing and publishing to an app store.
- Certificate authorities a person added to their Android phone themselves are likely not trusted,
  since Dart has its own checks. Untried.

## Consequences

- On iOS, downloads are part of the device's iCloud backup. On Android nothing is backed up or
  moved to a new phone.
- Downloaded files are not encrypted by the app; they rely on the phone's own protection.
- A kept copy doesn't change when the file on the server does.
- The AGPL and Apple's App Store terms are commonly held to conflict. Publishing there needs the
  copyright holders to decide on an exception first.
