# 0048: Read-along from the book's own narration

## Context

People want to see the words follow the voice. That needs to know when each sentence is said.
Working it out from the audio, or spreading a chapter's length over its text, gives a highlight
that drifts and can't be told from a right one.

## Decision

**Only real timings.** The web reader reads along with EPUB 3 Media Overlays: SMIL files in the
book that pair an element of a chapter with a stretch of a recording in the same book. Nothing is
estimated, aligned or generated. A book without overlays has no **Read along** button.

A separate audiobook edition of the same work is not paired with an ebook. No file says which of
its seconds read which words. Accepting a sync file would need a format people can actually make;
none was chosen.

**The server parses, the browser plays.** The manifest says which chapters have an overlay.
`GET /editions/{id}/book/narration?path=` gives one chapter's clips: element id, recording and
times. `GET /editions/{id}/book/audio?path=` sends a recording with byte ranges. The browser never
sees the SMIL.

The book is as hostile here as anywhere ([ADR 0010](0010-reading.md)):

- A link must stay inside the book. Addresses with a scheme or host, and paths that climb out, are
  dropped. Recordings are looked up as entries of the archive, never as files.
- An overlay is at most 8 MiB and 10,000 clips. A time that can't be made out drops the clip
  rather than being guessed. Only MP3, MP4, AAC and Ogg names are served, with `nosniff` and the
  sealing policy.
- A recording stored as it is in the archive is streamed from the book's file, up to 1 GiB. A
  compressed one, up to 128 MiB, is unpacked as it is sent; a range of it is answered with at most
  2 MiB, and the player asks again. The first kind costs no more than any file.

**Permission.** Reading needs access to the library, and so does this; *Download files* is not
needed. The recordings are audio, so they take one of the account's places
([ADR 0037](0037-account-limits.md)).

**In the reader.** The sentence being said is highlighted and marked `aria-current`, and its page
is turned to, or scrolled to. Where clips leave silence or jump, the recording is moved; where one
runs into the next, it is left alone. Chapters without an overlay are skipped. Pressing a narrated
element plays from it; by keyboard, **Previous** and **Next sentence**, the sentence slider and
play-from-this-page do the same.

Someone who turns away while listening is left where they are, with **Back to the narration** to
return. Paused and elsewhere, play starts from what is on screen.

**The saved place** is the ordinary reading place ([ADR 0006](0006-progress.md)), at the start of
the sentence being said. No table was added, and other devices and apps see it as they see any
reading.

## Consequences

- Only EPUB and KEPUB. An element whose id is lost in rebuilding the chapter, or is missing, is
  heard but not highlighted. A sentence longer than a page is not turned part way through.
- The overlay's skippable parts (page numbers, notes) are read like the rest, and
  `media:active-class` is ignored in favour of the reader's own highlight.
- Listening this way is not in the listening history or statistics, and does not count as reading
  time. There is no sleep timer, and leaving the reader stops it.
- Narration is not part of a copy kept in the browser, so it needs a connection.
- While a narrated chapter is open, tapping its sentences plays them, so tapping the side of a page
  turns it only where there is no sentence. Swiping and the buttons turn as before.
- The mobile app and apps on the Audiobookshelf routes are unchanged.
