# 0049: Library catalogues as sources, and suggested age ratings

**Decision.** Two more built-in sources stand beside Open Library: the German National Library
(DNB) and the Library of Congress. Each is turned on by itself and is off until then. Both work for
one book and for [many books](0023-matching-many-books.md), one source to a run. A run names its
source by one string, a built-in's name or a [plugin's](0044-plugins.md) id, so that all are chosen
and followed the same way. Plugins state no ages and have none suggested from them. An age that a
source states is kept as a *suggestion*, which only an administrator can apply.

**Why these.** Both answer SRU searches with MARC 21 records, so one reader serves both; neither
needs a key or an account; and both carry ages that somebody stated for the reader, which no other
service looked at does under terms we can follow. Google Books forbids permanent copies, and
Hardcover refused an automated read of its documentation, so its terms are not known. Terms and
limits are in [external assumptions](../architecture/external-assumptions.md). Neither needs a
key, so no new secret is stored.

**What is sent.** The title and the first author, and `Shelfphonic/version`. Nothing else.

**Records and matches.** A catalogue record is one edition. Records of text (not films or
recordings) with the same title and authors are read as one match. Its year is the earliest among
the records asked for, which is not necessarily when the book first appeared, so it is never
filled in without a person ticking it. Neither catalogue's covers are used: the DNB's are not part
of its CC0 data, and the Library of Congress has none in its records.

**Pace.** Each source has its own queue and its own rest after "too many requests": one request a
second for Open Library and the DNB, one every six seconds for the Library of Congress.

**Where an age comes from.**

| Source | Read | Not read |
|---|---|---|
| DNB | The publisher's `(Zielgruppe)ab N Jahre` (field 653) and `empfohlenes Alter: ab N Jahre` (926) | Shelves such as *Kinderbücher bis 11 Jahre*, school years |
| Library of Congress | Target audience (521): *Ages 8-12*, or bare ages where the field says they are an interest age | Film ratings, school and reading grades |
| Open Library | Nothing; it has no such field | |

Nothing is inferred from genres or subjects. Where editions differ, the highest age is taken.
These are recommendations of publishers and cataloguers, not a content rating, and some are
careless (a publisher may enter "from 1 to 99" for anything). That is why a person decides.

**Suggestions.** A search for one book, or a run, keeps the highest age among the results whose
title and authors are those the book has. It changes nothing. Administrators see suggestions that
differ from the book's rating under **Settings, Libraries** and on the book's edit page, with the
source's own words. Accepting writes the rating and locks it, as an edit does. Accepting one that
is lower than the book's rating is refused by the server unless it says `allow_lower`, and the web
client asks first. A rated book also becomes visible to accounts that don't see unrated ones, and
the page says so. A dismissed suggestion returns only if the source gives another age. API keys
can't reach suggestions.

**In files.** MOBI and AZW3 books carry Mobipocket's *Adult only* mark (EXTH 117 `yes`), now read as
18. The FB2 schema has no rating element, only free-form `custom-info` with no agreed names, and no
standard PDF or XMP property for a suitable age was found. Neither is read, rather than guessed.

**Checked with.** Records the two services returned in December 2026, read by hand through this
code, and stand-ins in CI.
