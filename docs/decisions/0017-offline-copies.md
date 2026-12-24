# 0017: Copies kept in the browser

**Decision.** The web app can keep audiobooks, EPUB, PDF and CBZ books and podcast episodes in the
browser, to play and read without a connection. The files are held in IndexedDB, in pieces. The
service worker answers the addresses the player and the readers already ask for, with byte ranges,
so they work the same with a connection and without one. No server route was added.

**Why IndexedDB.** A download must be able to stop and carry on. Each piece is written as it
arrives, and a resume asks for the rest with `Range` and `If-Range`. The Cache API can't add to an
entry, and writing to the browser's private file system is not available widely enough yet.

**What is kept.** Exactly what would be fetched while playing or reading: audio files and PDFs as
they are, and for an EPUB or comic the same chapters, stylesheets, pictures and pages the server
sends one at a time ([ADR 0010](0010-reading.md)). The reader still rebuilds every chapter from its
allow-list; a kept copy is no more trusted than the server's answer.

**Permission.** Reading and listening need access to the library. Keeping a copy is taking one, so
it also needs *Download files*. Audio and PDF files are fetched through `/files/{id}/content`,
which checks it. EPUB and comic parts and podcast episodes come through the routes used for reading
and playing, so there the rule is the web app's own: someone who may read a book could always save
what their browser shows.

**Whose it is.** The store belongs to one account.

- Signing out empties it, and so does the server saying the sign-in has ended.
- Another account signing in empties it before anything of theirs is shown.
- The service worker answers only for the account that owns the store, only requests made by a
  page (never an address opened by itself), and every answer carries `sandbox; default-src 'none'`.
- A download writes in the same transaction that checks the owner, so nothing is added after a
  removal.

**Access that is taken away.** Each time the app is opened, when the connection returns, and each
time the sign-in is renewed, the app asks the server about every kept item. A book the account can
no longer see, or any copy once *Download files* is withdrawn, is removed and listed as removed.
Without a connection this can't be known: a copy stays usable until the device next reaches the
server.

**Without a connection.** The server can't say who is signed in, so the app takes the owner of the
store, if anything is kept. Only what is kept can be opened. Places and listening are saved as
before ([ADR 0006](0006-progress.md)): each report carries how long ago it happened, so the newest
action wins, whichever device made it and however far along it was. A kept book also notes its own
place, to open there next time without a connection.

**Consequences.**

- It needs a service worker, so HTTPS unless the browser runs on the server's own computer.
- Downloads run in the page. Closing the tab stops them; they carry on when resumed.
- The browser may remove everything when the device runs short of space, whatever a page asks. The
  app asks for lasting storage, says when it was not given, and notices copies with parts missing.
- Nothing kept is encrypted. Someone with access to the browser's files can read it, as they can a
  downloaded file.
- A kept copy does not change when the file on the server does. Remove it and keep it again.
- Tried in Chromium only.
