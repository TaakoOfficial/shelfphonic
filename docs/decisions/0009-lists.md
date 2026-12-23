# 0009: Collections and playlists

**Decision.** Both are one thing: a named, ordered list of editions within one library. A list
with an owner is a playlist, which only that person sees, administrators included. A list without
one is a collection, which everyone with the library sees. Changing a collection takes the
*Edit book details* permission.

**One library per list.** Library access is the permission boundary
([ADR 0004](0004-works-and-editions.md)). A list that crossed it would show different books to
different people, and its order would mean different things. Audiobookshelf has the same rule.

**Editions, not works.** An entry has to say what plays, and Audiobookshelf's library items are
editions here ([ADR 0007](0007-app-api.md)). An ebook that belongs to an audiobook is stored as
that audiobook, so a book is on a list once whichever way it was added.

**Apps.** The Audiobookshelf routes behave as version 3.0.1 was observed to: a collection is made
with at least one book, and taking the last book off a playlist deletes it. The web interface
keeps an emptied playlist.

**Importing.** Lists come from the backup with the books that are here. A list is left out, and the
report says so, if none of its books are here or if its owner is skipped. It goes into the library
that holds most of its books. Importing again adds only what is missing. It doesn't rename,
reorder or remove anything, but it does put back a book that was taken off here and is still on the
list there.

**Limits.** 10,000 books to a list, and 1,000 lists for each person in each library, so that one
account can't fill the database.
