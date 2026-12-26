# 0028: Reading MOBI and AZW3 in the browser

**Decision.** The server reads the text of a MOBI or AZW3 itself and gives it out as it does an
EPUB: chapters, contents, stylesheets and pictures. Nothing is converted or kept, and no outside
tool is needed. The existing libraries are GPL programs or bindings to C code, and the part needed
is small.

**Two layouts.** The older MOBI text is one run of HTML. It is cut into chapters at page breaks,
and its links, which give a byte position, become links to a mark written there. AZW3 (KF8) stores
each chapter as a frame and the fragments that go into it, listed in an index; they are put
together on each request. A combined file holds both, and the KF8 one is read.

**Untrusted input.** The HTML is the book's own and is treated as an EPUB chapter is
([ADR 0010](0010-reading.md)). Every offset and length is checked, and the sizes, the number of
chapters and index entries, and the work of assembly are capped. Encrypted books are refused as
protected.

**Cost.** Each request unpacks the whole text again, which is quick for books of ordinary size.

**Places.** As in an EPUB. KOReader shares only how far through the book, and Audiobookshelf apps
can't exchange places in these formats.

**HUFF/CDIC** (added December 2026), which Amazon's own tools can use, is read too, with a
decoder of our own. Its tables are the book's, so they are held to bounds: at most 512 records of
tables, 262,144 phrases, 16 MiB of dictionary and 16 MiB of phrases that had to be unpacked,
phrases at most 32 deep and never made of themselves, 64 KiB from any one text record (and 32 MB
in all, as for the other layouts) and 67 million codes decoded in one reading.

**Not covered.** Embedded fonts are not used.

**Checked with.** Books written for the purpose and converted by Calibre 9.21 to the older,
combined, uncompressed and AZW3 layouts. Small ones are kept as test files. No tool at hand writes
HUFF/CDIC, so the tests repack those books with a writer of their own, and once, by hand, its
output was read back byte for byte with KindleUnpack's decoder (December 2026). **No book made by
Amazon or KindleGen, HUFF/CDIC or otherwise, has been tried.**
