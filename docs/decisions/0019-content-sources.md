# 0019: Sources of free books

## Decision

Project Gutenberg, Standard Ebooks and LibriVox can each be turned on by an administrator. All
are off until then, and the server sends them nothing. A person with the *Add free books*
permission searches or browses one and adds a book to a library they can see. The server fetches
it; the browser never contacts the source.

Each source implements one small interface (`ContentProvider`): describe itself, search, list the
files that make up one book, and open one of those files. The queue, limits, placing of files and
the permission checks are written once, around it.

## What each source's rules allow

The published terms, as read, are in [external assumptions](../architecture/external-assumptions.md).
What follows from them:

- **Project Gutenberg** forbids automated use of its website. Nothing is asked of it. The catalogue
  file it publishes for programs and the books both come from its mirror at `gutenberg.pglaf.org`,
  one request at a time, two seconds apart, at most 100 books in a day. The OPDS feed is not used:
  it requires a contact address in every request.
- **Standard Ebooks** opens only its feed of the newest releases to everyone. The full catalogue
  feeds are for supporters, who identify themselves by email address. So only the newest releases
  are offered. Sending a supporter's address was not built.
- **LibriVox** publishes an API and asks for requests several seconds apart, so they are five
  seconds apart. Its search matches the start of a title, or an author's whole family name, and
  the app says so. Its files are at the Internet Archive, fetched one at a time under the
  application's name and version.

A source that answers "too many requests", or refuses, is left alone for as long as it says, or
ten minutes.

## Where books go

An administrator chooses one folder for each library that takes added books. It must be allowed
as a library folder is, and must not overlap another library. A folder outside the library's own
becomes one of them, so that scans find what is put there. It is checked again before every
download.

A book is put together in `.shelfphonic-incoming` inside that folder, which scans skip, and then
moved to `Author/Title (Source)/`, which must not exist. Nothing that was already there is
overwritten, renamed or removed. Names from the source are reduced to one safe path component
each. A scan follows.

**Why one folder chosen in advance.** The person adding a book picks a library, not a path, so
nobody but an administrator decides where the server writes.

## Limits

A queue of 20, of which 5 for one person, fetched one book at a time and kept across restarts. 100
books a day from each ebook source and 50 from LibriVox, for the whole server, of which someone
who is not an administrator may ask for a quarter. 200 MB for an
ebook, 1 GB for an audio file, `SHELFPHONIC_CONTENT_MAX_BOOK_MB` for a book in all. Each person
has two searches at once. Permission and library access are checked again when a queued book's
turn comes.

## Consequences

- Added books are ordinary files. Turning a source off, or clearing the list, keeps them.
- Cancelling is noticed between files and every few megabytes.
- Gutenberg's catalogue has no rights column, so the few books it holds under copyright by
  permission are listed with the rest. The note on the source tells people to check their law.
- The catalogue is some 20 MB, kept in the data folder and in memory, and fetched again weekly.
