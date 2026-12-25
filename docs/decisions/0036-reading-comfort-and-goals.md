# 0036: Typography, your own fonts, scrolling and goals

## Typography

Line spacing (four steps), margins (three) and the font are chosen in the reader and kept on the
device, like the text size. The fonts on offer are a serif, a sans-serif, a monospace and the
person's own. A book can't set any of these: the properties it may style are those of
[ADR 0010](0010-reading.md), and neither family nor line height is among them.

## Your own fonts

**Where.** On the server, per account, in the database: backups hold them, they are deleted with
the account, and there are no file names or paths to get wrong. A file is 5 MB at most and an
account keeps 10, so one can fill 50 MB.

**What is taken.** TrueType, OpenType and WOFF. Before a file is kept, its container is read,
every table must lie inside it, a compressed table must unpack to exactly the size it states, and
the tables a font can't draw without must be there. Glyph data is not examined: the browser's own
font sanitiser does that before drawing. WOFF2 is refused, as checking it takes a Brotli decoder.
Bytes after the last table are allowed, because some sellers put a mark there.

**How it is served.** Only to its owner, signed in, with `nosniff`, as an attachment, not stored,
and with `sandbox; default-src 'none'`. API keys don't reach fonts.

**How it reaches the page.** The app fetches the bytes like any other data and makes a `FontFace`
from them in the book's frame. **The content security policy and the frame's sandbox are
unchanged.** A font made from bytes is not a fetch, so no source has to be allowed, and the frame
still can't run scripts. An `@font-face` rule with an address was rejected: the request would
carry no access token.

**Offline.** The list and each font used are kept in the browser beside the offline copies, and
are removed with them on sign-out or when another account signs in.

## Continuous scrolling

A choice between pages and scrolling, for EPUB, FB2, MOBI and AZW3. The same frame and the same
rebuilt chapters are used. Each chapter is its own element, with the next added before the reader
reaches it and the one before when scrolling back; those more than two away are removed, so a long
book is never all in memory. The words being read are held still while chapters come and go.

Places are unchanged: `chapter:character`, where the character is the first one below the top of
the screen. Highlights, bookmarks and reading positions made in one layout work in the other.

A chapter is at least a screen high, so any place in it can be brought to the top; a very short
one leaves space after it. A chapter's stylesheets are kept to that chapter with `@scope`. In a
browser without it, chapters on screen share their styles, which are typography only.

## Goals

Books to finish in a calendar year, and minutes of listening in a day. Only the targets are
stored. Progress is worked out in the browser from the statistics of
[ADR 0014](0014-statistics-and-smart-collections.md), so it can't disagree with them.

A book counts in the year it was first finished, read or heard, including when it was marked
finished by hand or brought over by an import with its date. There is no daily reading goal,
because time spent reading isn't recorded, and recording it would mean guessing whether someone
with a page open is reading. A day counts whole minutes, never rounded up to the goal. "Reached on
N of the last 7 days" measures past days against today's goal, as goals keep no history.

Each account sees only its own; no route takes an account to name. API keys reach goals as they
reach statistics.

## Consequences

- Choices of layout and type don't follow a person between devices.
- The audiobook apps don't see fonts or goals.
- Scrolling and uploaded fonts have only been tried in Chromium.
