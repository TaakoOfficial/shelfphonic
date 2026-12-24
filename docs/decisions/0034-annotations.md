# 0034: Highlights, notes and bookmarks

## Context

People want to mark what they read: highlight a passage, write a note on it, and keep a place to
come back to. A book here is rebuilt in the browser from a list of allowed elements
([ADR 0010](0010-reading.md)), and its file can be moved, rescanned or replaced.

## Decision

**What can be marked.** In running text (EPUB, FB2, MOBI and AZW3) a selected passage is
highlighted in one of four colours, or a page is bookmarked. PDFs and comics have page bookmarks
only. Each can carry a note.

**Where it is kept.** On the server, in its own table, per person and edition. Everything asks for
access to the library, as reading does, and only ever returns the asker's own; there is no way for
an administrator to read another person's. Losing access hides them, and getting it back shows
them again.

**Where a place is.** In running text: the chapter's name inside the book and its number, the
start and end in characters of the chapter's text, and the words themselves with up to 32
characters on each side. To show one, the words are looked for in the chapter. The surroundings
and then the old position decide between repeats. A short quote whose surroundings have changed
is not matched. If the words aren't in their chapter, "Go to" looks through the others. A place
that can't be found is said to be missing; nothing is put somewhere else on a guess. A change to
the words themselves, even to their spacing, loses the place but keeps the note and the quote.
In a PDF or comic a place is a page number.

**Surviving rescans.** Annotations belong to the edition, which keeps its identity when its files
are moved, renamed or replaced in place. They are deleted with it: when an administrator removes
missing books, or a regrouping leaves an edition without files. The same book in another format is
another edition, with its own annotations.

**Drawing them.** After a chapter is rebuilt, the reader wraps highlighted text in an element of
its own. The text is split, not changed, so reading positions and other highlights are unaffected.
The rules for what a book may contain, the frame's sandbox and the content security policy are
unchanged. A book can't make such an element itself, as it isn't on the allowed list.

**Without a connection** they are read only. A kept copy holds the list as last seen; adding,
changing and removing need the server. Queuing changes to send later would need a way to merge
what two devices did to the same note, and to keep a removal from being undone by an older change,
which is not worth it for a first version.

**Export** is per book, as Markdown or JSON. Words from the book are escaped in Markdown, so that a
book can't put a picture or a link into the file. The person's own notes are written as typed.

## Consequences

- A passage that crosses two chapters can't be highlighted, and one is 2000 characters at most.
  A person can have 2000 annotations in one book.
- Choosing words without a pointer is by sentence: the reader lists those that begin on the page.
- Apps don't see any of this. The Audiobookshelf routes and KOReader sync are unchanged.
- There is no list of annotations across books yet.
