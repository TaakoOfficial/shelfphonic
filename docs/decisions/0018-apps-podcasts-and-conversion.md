# 18. Podcasts, conversion, smart collections and reading places in the app API

Date: 2026-12-23. Status: accepted. Extends [ADR 0007](0007-app-api.md).

## Context

The app API served audiobooks and ebooks. Podcasts ([ADR 0013](0013-podcasts.md)), audio
conversion, smart collections ([ADR 0014](0014-statistics-and-smart-collections.md)) and
reading places ([ADR 0010](0010-reading.md)) existed only in the browser. As before, the shapes
come from the public API documentation and from what open-source apps request and parse, not
from Audiobookshelf's source. No phone app was available to try any of it.

## Decisions

**Podcasts are one library with the id `podcasts`.** Apps expect a podcast to be an item of a
library of that kind. Podcasts belong to no library here and everyone signed in sees them, so
the library is made up, appears once there is a podcast, and is listed for restricted accounts
too. An episode's id is also its "ino", the name apps use to fetch its file. Feed and file
addresses are never sent. Show notes are turned back into HTML with everything escaped, since
apps display descriptions as HTML.

**Episodes play through the same sessions, places and history as in the browser.** Migration
0014 adds to `episode_sessions` what an open session needs: the sign-in behind it, the player's
name and when it was closed.

**Conversion is HLS.** The official apps play converted audio only as a playlist
(`playMethod` 2), and ask for it after a file fails (`forceTranscode`). Other apps say what
they can play (`supportedMimeTypes`). The MP3 stream of the web player has no lengths or byte
ranges, so a player could not seek in it. Instead a playlist lists ten-second MPEG-TS
segments, each converted when asked for and held in memory only until sent. The playlist is
addressed by the session's id, like the files. Segments use the same limit on conversions as
the web player, wait up to 20 seconds for a turn, and one account can have three in hand.
An episode with no downloaded copy is converted from the publisher's file
([ADR 0013](0013-podcasts.md)). A book in a bucket or on a WebDAV server is
converted from the copy of it kept in the cache, as for the web player, unless a file is larger
than the whole cache. (At first apps were refused these, though the browser was not.) An episode
is measured first, because feeds are often wrong about length.

**Smart collections appear among the collections, read-only.** At most ten, with at most 50
books each, and those matching nothing are left out, so a request stays bounded. A change to
one is refused with a sentence saying to use the browser. Apps are not told when what matches
changes.

**Reading places.** Apps see one record per book. Reading updates select the same ebook
as the catalogue and leave listening alone. PDF and comic pages transfer directly. The web
reader rebuilds the EPUB document, so resolving a pointer into the original tree would be
unreliable. Keep the app's CFI for other apps and use the fraction read in the browser.
See the [compatibility notes](../abs-compatibility/README.md#reading-places).

**WMA is always converted.** The scanner takes in `.wma` files (FFmpeg's `asf` demuxer is the one
addition to what the media tools may read), though no browser or phone plays them. So the server
says so: each file of a book carries `needs_conversion`, and the web player asks for the converted
audio from the start instead of waiting for the browser to fail. In the app API a client that names
what it can play gets the converted session unless it names `audio/x-ms-wma`. One that names
nothing gets it for WMA too, where it gets every other format as it is. `forceDirectPlay` still
gets the original. Copy-protected WMA is not told apart when scanning: it is listed, and fails
when played.

## Consequences

- Positions saved from apps for episodes are not cut to the feed's length, which is often wrong.
- Converted sound is MP3 at 96 kbit/s, and the joins between segments may be audible.
- A smart collection with more than 50 books shows the first 50 by title, with no sign of more.
