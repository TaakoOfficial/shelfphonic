# 0027: Reading FB2 in the browser

**Decision.** The server turns an FB2 into the same outline, chapters and pictures it gives out for
an EPUB. The web reader, offline copies and reading places need no code of their own. Each section
of the main text is a chapter, and each further body, where notes are, is one too.

**Untrusted input.** Only named FB2 elements are written out, and every piece of text and every
attribute is escaped. The browser then rebuilds the page from its allow-list, as for an EPUB
([ADR 0010](0010-reading.md)). Files over 64 MB, very deep nesting and more than a million elements
are refused. A picture is sent only if its first bytes say it is one.

**Cost.** Nothing is kept between requests, so each chapter or picture reads the file again. That is
cheap for the usual book of a few megabytes, and the number read at once is already limited.

**Places.** A place is `chapter:character`, as in an EPUB. KOReader's position inside an FB2 says
nothing about these chapters, so only how far through the book carries over. Audiobookshelf apps
can't exchange FB2 places.

**Not covered.** The book's own stylesheet. (FB2 books kept in a ZIP are read since December 2026, see
[ADR 0026](0026-ebook-details.md).) A book without sections
is one long chapter.

**Checked with.** A book converted by Calibre 9.21 and one written by hand, read in Chromium
(December 2026).
