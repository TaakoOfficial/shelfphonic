# 0014: Statistics, smart collections and forgiving search

## Statistics

**Decision.** Worked out on request from what is already recorded: `listening_sessions` for time,
and the finished marks in `progress` and `reading`. No counters are kept and nothing is estimated,
so there is no time for reading, which isn't recorded. Each account sees only its own, and the
route takes no account to name.

A day is the listener's calendar day, as in listening history, so the request says what day it is
there. A day keeps a streak going with one minute of listening. A book counts as finished once,
however many editions of it were finished. Names of books and people are limited to libraries the
account can still see; daily totals are not, as they name nothing.

**Cost.** Deleting an edition deletes its sessions, so its time leaves the totals.

## Smart collections

**Decision.** A separate thing from the lists of [ADR 0009](0009-lists.md): rules, no entries, no
order of its own. Membership is the answer to a query, so it can't go stale. It has one library,
for the reason lists do, and is private or shared in the same way, with the same permission.

Rules are conditions joined by all or any, with one level of groups, which covers "this and one of
those" without a tree editor. They hold names, not ids: people, genres and series are removed when
nothing refers to them and come back with new ids, which would quietly empty a saved rule. A
condition on progress is answered for whoever is looking.

**Apps.** Not shown to Audiobookshelf apps. Their collections are whole ordered lists that can be
edited, sent without paging; a rule can match a whole library. The routes they use are unchanged.

## Forgiving search

**Decision.** Correct the words, not the books. When a search finds fewer than five books, each
word of four letters or more is compared with the words in the full-text index (`fts5vocab`), by
counting added, dropped, changed and swapped letters: one mistake up to seven letters, two beyond.
The close words join the query as alternatives, and books matching what was typed are ordered
first. When something was already found, a word is only corrected if the index lacks it or has a
near neighbour ten times as often, so a title spelled right isn't padded with neighbours.

The words come from the index itself, so there is nothing to keep in step and no second index on
disk. The price is that a correction reads all of them: see
[performance](../performance/README.md#correcting-spellings). If that grows too slow, the next
step is keeping the words in memory.

**Not covered.** Words of three letters or fewer, numbers, a half-typed word with a mistake, and a
missing or extra space.
