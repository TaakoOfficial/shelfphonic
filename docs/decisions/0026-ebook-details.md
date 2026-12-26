# 0026: Details from FB2, MOBI, AZW3 and PDF books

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

**PDF** (added December 2026). Title, author, subject and page count come from the file's
information dictionary, with a small reader of our own. `lopdf` 0.48 was tried first and left out:
a crafted file of 1.6 MB, in which each stream's length is given as the next stream, overflows its
stack, which ends the whole server. Ours follows a reference one step and no further.

PDF titles are often left over from whatever program made the file, so titles that are a file name
or a placeholder are dropped, and so are authors such as `admin`. A PDF only names a book that
holds nothing but PDFs: one beside an audiobook or EPUB is as likely a booklet or maps.

**Not covered.** XMP metadata. The details
of encrypted PDFs, including those anyone may open, and sometimes their page count. Broken files
are not repaired: they are left to their names and not reported as damaged, since viewers open
many of them.

**Checked with.** Books converted by Calibre 9.21 to FB2, MOBI and AZW3, and PDFs made by
Chromium, pdfTeX, qpdf and Ghostscript, by hand (December 2026). CI tests use files written by the
tests.

## PDF covers

Added December 2026. A book that is nothing but PDFs, with no picture in its folder, gets its
first page as its cover, at most 1200 pixels on its longer side.

**Who draws it.** Poppler's `pdftoppm`, a program of its own started through the
[media tool launcher](0024-media-tool-launcher.md), as FFmpeg is: on Linux it can read the system's
folders and that one file, open no socket and start no process. It has 1 GiB of address space and
30 seconds, on Windows and macOS only as far as the launcher limits tools there. What it writes is
capped and then decoded and saved again like any cover. Fontconfig's settings in `/etc/fonts` and
`/var/cache/fontconfig` were added to what a tool may read.

**Why not a renderer inside the server.** A renderer is a large parser of hostile input, and a
stack overflow or a runaway allocation in it would take the whole server with it, as `lopdf` did
above. A Rust renderer (`hayro`) would still have had to run in a process of its own, and is young.
Bindings to PDFium or MuPDF are native code with `unsafe` around it, and MuPDF's licence and
build are a burden. Poppler is mature, packaged everywhere and GPL, which as a separate program is
no different from Debian's FFmpeg.

**Without it.** The book has no cover, its file is not marked as damaged, and the server says at
start how to get one. The container image installs `poppler-utils` and `poppler-data`. A library
scanned without it gets its covers from **Read every file again** once it is there.

**Which cover wins.** A drawn page only fills a gap. It never replaces a cover the book has, so a
changed PDF keeps the page first drawn. Books that also hold an audiobook or an EPUB are left
alone, as a PDF beside them is as likely a booklet or maps.

**Checked with.** Poppler 25.03 from Debian trixie under the sandbox, with PDFs written by the
tests. Real-world PDFs, very large pages, Poppler on Windows or macOS, and ARM were not tried.
