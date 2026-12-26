# 0034: Highlights, notes and bookmarks

## Context

People want to mark what they read: highlight a passage, write a note on it, and keep a place to
come back to. A book here is rebuilt in the browser from a list of allowed elements
([ADR 0010](0010-reading.md)), and its file can be moved, rescanned or replaced.

## Decision

**What can be marked.** In running text (EPUB, FB2, MOBI and AZW3) a selected passage is
highlighted in one of four colours, or a page is bookmarked. In a PDF a passage of one page is
highlighted, or a page bookmarked. Comics have page bookmarks only. Each can carry a note.

**Where it is kept.** On the server, in its own table, per person and edition. Everything asks for
access to the library, as reading does, and only ever returns the asker's own; there is no way for
an administrator to read another person's. Losing access hides them, and getting it back shows
them again.

**Where a place is.** In running text: the chapter's name inside the book and its number, the
start and end in characters of the chapter's text, and the words themselves with up to 32
characters on each side. To show one, the words are looked for in the chapter. The surroundings
and then the old position decide between repeats. A short quote whose surroundings have changed
is not matched. If the words aren't in their chapter or PDF page, "Go to" looks through the others. A place
that can't be found is said to be missing; nothing is put somewhere else on a guess. A change to
the words themselves, even to their spacing, loses the place but keeps the note and the quote.
In a comic a place is a page number. In a PDF a bookmark is too, and a highlight is the page and,
in that page's text as pdf.js gives it with a line's end counted as a space, the same start, end
and words. The API carries it as an anchor whose `chapter` is the page counted from zero. A scanned
page without text has nothing to select. A PDF holds any number of highlights to a page and one
bookmark (migration 0042 narrowed the unique index).

**Surviving rescans.** Annotations belong to the edition, which keeps its identity when its files
are moved, renamed or replaced in place. They are deleted with it: when an administrator removes
missing books, or a regrouping leaves an edition without files. The same book in another format is
another edition, with its own annotations.

**Drawing them.** After a chapter is rebuilt, the reader wraps highlighted text in an element of
its own. The text is split, not changed, so reading positions and other highlights are unaffected.
The rules for what a book may contain, the frame's sandbox and the content security policy are
unchanged. A book can't make such an element itself, as it isn't on the allowed list.

**Without a connection** marks can be made, changed and removed, in ebooks, PDFs and comics, and
bookmarks in audiobooks. Every change goes through one queue, with a connection or without: the
browser keeps it in `localStorage`, per account, and sends it oldest first. At most one change
waits for each thing; a second is folded into it. A kept copy holds the lists last seen, and the
waiting changes are laid over them. The queue is sent when a page of the app is opened, when the
connection returns, and before a list is read. Only one tab sends at a time.

**When devices disagree.** The aim is that nothing written is lost without being said.

- A new annotation carries an id chosen by the client, so sending it again makes no second one.
  Removals are remembered by id for 400 days, so a late request can't bring one back.
- A changed note carries the note it was written over. If the server holds another by then, both
  are kept, one after the other with a `---` line between. The same page bookmarked on two devices
  keeps both notes the same way. A colour is whatever arrived last.
- A removal carries the version that was removed. If it has changed since, it stays, and the
  person is told.
- A change to something removed elsewhere is not saved. The person is told, and shown what they
  had written, until they dismiss it. The same goes for anything the server refuses for good.
- A recording's bookmark has no id, only its second. A late change says how long ago it was made:
  a removal made after it stands. A removal carries the name it saw. Two names for one second are
  joined with ` / `.

Requests without these fields behave as before, so apps are unaffected.

**Across books.** `GET /api/v1/annotations` lists the asker's highlights, notes and ebook
bookmarks, newest first, filtered by words (in the passage, note or title, ignoring case), by
highlight, note or bookmark, and by colour. It takes the caller's scope, so a book out of reach is
not there. The words are matched in the server rather than in SQL, so case is ignored the same way
on SQLite and PostgreSQL. Each entry opens the reader at its place. Audiobook bookmarks, which
are times with names, are not in this list.

**Export** is per book, as Markdown or JSON. Words from the book are escaped in Markdown, so that a
book can't put a picture or a link into the file. The person's own notes are written as typed.

## Consequences

- Waiting changes, with their notes, stay in the browser until sent, also after signing out, and
  are only sent by the account that made them. Kept copies are still removed on sign-out.
- A joined note can be longer than the 10,000 characters a note may be typed to; it has to be
  shortened before it can be edited.
- The list across books reads all of one person's marks for each request.
- A passage that crosses two chapters, or two PDF pages, can't be highlighted, and one is 2000 characters at most.
  A person can have 2000 annotations in one book.
- Choosing words without a pointer is by sentence: the reader lists those that begin on the page.
- Apps don't see any of this. The Audiobookshelf routes and KOReader sync are unchanged.
- The list across books needs a connection.
- The server's tests pass on SQLite and PostgreSQL 18; the browser tests ran on SQLite in
  Chromium only. Not tried: real phones, Safari and Firefox, scanned, right-to-left or large PDFs,
  and two tabs marking the same book at once.
