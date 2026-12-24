# 0035. Play queue, series autoplay and stepping back after a pause

## Context

A listener finishing a book, or coming back to one after a day, had to find the next book or the
lost thread by hand. Lists already played through, but making a list is a lot to ask for "this one
next".

## Decision

All three are the web player's own, kept in the browser. The server and its API are unchanged.

**Order.** When something finishes: the queue, then the rest of the list being played, then the
next book of the series. A list stops at its end. A sleep timer that has run out, or set to the end
of the chapter, stops everything. Reaching the end by moving the slider while paused starts
nothing.

**Queue.** Audiobooks and podcast episodes, per account and per device, in `localStorage`. There is
already a lasting, shared home for an ordered set of books: playlists. A queue is for now, and
works without a connection by being local. Something that no longer exists, or may no longer be
seen, is taken off and named. Anything else that fails to open stays in the queue.

**Series.** The server's work list, filtered by series and already limited to what the person may
see, gives the books. The next one has a higher number than the current one; an omnibus numbered
`1-3` is followed by 4. A book without a number has no known place, so nothing follows it. The book
is announced for ten seconds, with **Play now** and **Don't play**, before it starts. Without a
connection only books kept on the device count, and only the very next number, so that a missing
book is never passed over. It is on by default.

**Stepping back.** 5 seconds after a minute's pause, 10 after ten minutes, 20 after an hour and 30
after a day, never before the start. It also applies when something is opened again, by the age of
its saved place. It is on by default.

Until playing passes the old place again, the old place is what is saved. So stepping back never
moves anyone's progress backwards, and pausing several times doesn't add up. Choosing a place,
with the slider, a chapter or a bookmark, saves that place at once as before.

## Consequences

- The age of a saved place is the device's clock less the server's time, so a wrong clock can give
  a wrong step, of 30 seconds at most.
- A phone that suspends a page in the background may not start the announced book until the page
  is looked at again.
- A queue does not follow its owner to another device, and apps don't see it. Signing out from the
  account page removes it; a sign-in that merely expires does not.
- Saving now waits ten seconds after pressing play, so that an old place on this device does not
  overwrite a newer one before it has been asked for.
