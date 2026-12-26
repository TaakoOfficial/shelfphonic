# 0013: Podcasts

**Decision.** Podcasts have their own tables. They are not libraries, works or editions, and every
signed-in account sees all of them. Subscribing, changing, refreshing, removing, downloading, and
OPML import and export need the *Add podcasts and download episodes* permission, which administrators always have.

**Why.** An episode has no authors, series, editions or files on disk to group, and comes and goes
with a feed. Fitting it into the book catalogue would have put exceptions into every query there.
Subscribing makes the server fetch from the internet and fill its disk, so it is not for everyone.

**Fetching.** A feed, and every address in it, is chosen by strangers. All of it goes through the
guarded outbound client, with these rules on top:

- Up to 8 redirects, each checked like the first address, never from HTTPS to HTTP.
- No user name or password in an address, and errors and logs never contain an address: private
  feeds carry their secret in it.
- Private networks have their own list, `SHELFPHONIC_PODCAST_ALLOW`, apart from the one for S3.
  Whoever writes a feed decides where the server is sent, so allowing a storage server must not
  also open it to feeds.
- Every body has a size limit: 20 MB for a feed, 10 MB for artwork, and the episode limit for
  audio. Feeds and artwork must arrive within 90 seconds, a download within two hours.

**Parsing.** The XML parser never expands entities a document defines, and limits depth, fields and
items. Show notes are not kept as HTML. They are reduced to paragraphs, list items and headings,
made of text runs that may link to an `http` or `https` address, and the web app builds the page
from those. There is no HTML to sanitise in the browser, and no sanitiser library to depend on.

**Playing.** A listener never connects to the podcast's server. The server plays its own copy, or
passes the episode on with byte ranges, under its own content type and a `sandbox` policy. At most
32 episodes are passed on at once, 6 to one person.

**Downloads.** Copies go to `podcasts/` in the data folder, never into a library's folders, one
download at a time. The queue is a column in the database, so it survives a restart. Automatic
downloading takes the newest episode when a podcast is added or the setting is turned on, then up
to 3 new ones at each reading. *Keep* removes the oldest automatic copies; a copy someone asked for
stays until it is removed. A failed download is not retried by itself.

**Listening.** The rule of [ADR 0006](0006-progress.md) applies unchanged. The length a feed states
is often wrong, so the length a player measures is stored with each person's place, and only that
one limits a position. Listening history has its own table for episodes and is read together with
the one for books.

**Consequences.**

- A person limited to some libraries still sees every podcast.
- Database backups hold subscriptions, places and history, not the downloaded files. A missing copy
  is played from the podcast's server.
- A feed that moves and only says so inside itself (`itunes:new-feed-url`) is not followed. HTTP
  redirects are, at every reading, but the stored address stays.
- Episodes have no artwork of their own. An audio episode the browser can't decode is converted,
  downloaded or not. Without a copy FFmpeg is given a loopback address, and the server fetches the
  asked-for ranges through the same guarded client as feeds, so the rules on private addresses and
  redirects hold, and the download size limit applies. A publisher that ignores ranges is refused.
- The API for Audiobookshelf apps does not include podcasts.

## Video (added December 2026)

An episode with no audio enclosure but an MP4 or WebM video one was left out; it is now taken.
Audio is still preferred where a feed gives both, since it is what most people want and a fraction
of the size. The web player keeps its audio element for everything that is sound and uses a second,
video, element only for these, so that books play exactly as before. Phone apps are given the
episode with its video type, and converting it for them yields the sound alone.

Video is never converted for a browser that can't decode it: re-encoding video takes far more of a
machine than audio does. A migration has every feed read in full once, so that episodes left out
before appear. A podcast that downloads by itself may then fetch up to three of them.
