# 0026: Details from FB2, MOBI and AZW3 books

**Decision.** Read what these files say about themselves with two small parsers of our own, beside
the EPUB one. No existing library was needed: only the details and the cover are wanted, not the
text.

**What is read.**

- **FB2**: the book's own description (title, authors, annotation, language, series) and the
  publisher's (publisher, year, ISBN), and the cover written into the file. Text may be in any
  encoding the file declares. Who typed the file up is ignored, and so are genres, which are codes
  such as `sf_history` that would show as they are.
- **MOBI and AZW3**: title, authors, publisher, description, ISBN, ASIN, subjects as genres, date,
  language and cover from the first record and the picture it names. The formats as Calibre writes
  them hold no series. Nothing is decompressed or decrypted, so a book protected by its seller still
  has its details read, and stays protected.

**Untrusted input.** Sizes are capped: an FB2 over 64 MB is listed by its name, a MOBI's first
record may be 1 MB and its cover as large as any other cover. Entities a document defines are never
expanded. A damaged file is reported on the book and does not stop the scan.

**Remote storage.** Like EPUB and CBZ files, these are now fetched into the cache to be read,
where before only their ends were sampled.

**Books already there.** A migration forgets when these files were last changed, so the next scan
reads them again. Fields that were edited or chosen stay locked, as for any scan.

**Zipped FB2** (added December 2026). FB2 books are commonly passed around zipped, so a file named
`.fb2.zip` or `.fbz` is a book of its own format, `fbz`. Any other ZIP is still no book. The
archive must hold exactly one `.fb2` entry, which is read into memory under the same 64 MB cap,
whatever size the archive gives for it, and nothing is unpacked to disk. Downloads and apps get the
file as it is kept.

**Not covered.** PDF details, which are often left over from whatever program made the file.

**Checked with.** Books converted by Calibre 9.21 to all three formats, by hand (December 2026). CI
tests use files written by the tests.
