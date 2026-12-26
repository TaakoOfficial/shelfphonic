# 0023: Matching many books at once

**Decision.** A person who may edit books starts a *run* over books they pick, or over a
library's books that lack a description, cover, year, genre or author. One worker looks them up,
one at a time, on the one source chosen for that run: Open Library, a library catalogue
([ADR 0049](0049-lookup-sources.md)) or a metadata plugin ([ADR 0044](0044-plugins.md)). What it
finds waits for that person, unless they asked for certain matches to be used. It extends
[ADR 0015](0015-metadata.md), which allowed one lookup at a time only.

**Plugins.** A plugin needs `metadata.match_many`, and no built-in source need be on. The same
worker, caps and resting apply. Nothing it finds is called certain or used without a person,
whatever was asked: it decides what it returns, so it could meet the rule below by copying the
question.

**What may be written.** A field edited by hand is never written, whoever asks. Without a choice
made for that one book (certain matches, or accepting several together), only empty fields are
filled. Replacing what a scan found takes ticking it on that book. The check is made in the same
transaction as the write, so an edit made during a lookup is safe. What is written is locked
against scans, like any edit. Source files are only read.

**When a match is certain.** All of these:

- the title is the same, ignoring case, accents and punctuation, and subtitles don't disagree;
- the book has an author, and the match names exactly the same authors, spelled the same
  ("Shelley, Mary" counts as "Mary Shelley"; initials are not filled in);
- no other result satisfies the two points above;
- the match was not first published after the year the book already gives.

The rule prefers leaving a right match for review to using a wrong one. It is off unless chosen
for that run.

**Asking politely.** Open Library allows one request a second to callers who give no contact
address, and asks not to be used for bulk downloads. A run is therefore capped at 500 books, each
person has one run at a time, one worker serves all of them in turn, and it rests two seconds after
each book, so it stays under the allowed rate. A description is asked for only when the book has none, and a cover only when one is
going to be used. A person's own lookup always goes first: the worker takes a place in the
request queue only when the queue is empty. "Too many requests" leaves the service alone for
fifteen minutes; an unreachable service is retried with growing waits, and a book that fails five
times is set aside. The other sources keep to their own rates, and one source's rest holds up no run
that asks another.

**Keeping the state.** `match_runs` and `match_items` hold the run, so it carries on after a
restart, and repeating an interrupted step is harmless. The worker checks the person's account
and permissions before acting, and stops the run if they may no longer edit. While looking up is
turned off, nothing is sent and the run waits. A plugin that is off or waits for approval is waited
for, and removing it stops the run; what it found can still be reviewed.

**Not done.** Running without anybody asking (on new books, say), seeing other people's runs,
and choosing a different search result during review: the book's edit screen does that. Series,
ISBN, publisher and language are not taken, for the reasons in ADR 0015.
