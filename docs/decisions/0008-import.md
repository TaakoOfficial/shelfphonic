# 0008: Importing from an Audiobookshelf backup

**Decision.** The import reads the backup file that Audiobookshelf makes itself. It never connects
to the other server, so it can't change it. One file holds everyone's data, where the API would
give out only what one account may see.

The database is copied out of the backup and opened read-only. It is deleted when the import is
done or discarded, after an hour, and when the server starts, because it holds password hashes.

**The trial run is the import, undone.** Both do the same work in one transaction. A trial run
rolls it back. So the preview can't promise something else than the import does, and an import
that fails halfway leaves nothing behind. The cost is that other changes wait while either runs.

**Finding the books.** The folders above a library differ between servers, and in Docker nearly
always. The part below usually doesn't. A book matches when one path ends with the other. If
several fit, the difference in folders that explains most of the other books wins. That finds any
mapping an administrator could have typed, so there is nothing to type.

A book that isn't at its path is looked for by ASIN, ISBN, or title and author, and then only if
its length agrees within half a percent. If more than one fits, none is chosen.

**Lengths decide what comes over.** A position in a recording of another length would be wrong, so
only "finished" and the listening history come over for it. The report says so.

**Positions** follow [ADR 0006](0006-progress.md): the newest wins, with the time from the backup.
The exception is a position here at the very start of a book, which opening it for a moment
leaves behind: the imported one replaces it, even though it is older. So someone who went back to
the start here and imports again gets their old place back.
Importing again adds nothing twice, so someone can import, keep using the old server for a week,
and import again.

**Collections and playlists** come over as described in [ADR 0009](0009-lists.md).

**Passwords.** Audiobookshelf stores bcrypt hashes. They are kept, so people sign in as before, and
replaced by Argon2id at the first sign-in. A hash with a cost above 14 is refused, since anyone
could make the server compute it.

**Access never grows.**

- An account limited to libraries gets only those here that hold at least half the audiobooks of
  one it could see.
- An account limited by tag, or kept from explicit books when there are some, starts turned off.
  Shelfphonic has no such limits yet.
- Someone added to an existing account changes nothing about that account.

**Sources.** The format was learned from backups, not from Audiobookshelf's source code. Columns
that aren't needed are not read. Backups made by 2.3.0, 2.7.0, 2.17.5, 2.26.0 and 3.0.1 have been
imported and compared with what the server that made them gives its apps. 2.3.0 doesn't store a
book's length, so the lengths of its files are added up.
