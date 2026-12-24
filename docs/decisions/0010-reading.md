# 0010: Reading in the browser

**Decision.** EPUB, PDF and CBZ books are read in the web app ([FB2](0027-fb2-reading.md), [MOBI and AZW3](0028-mobi-reading.md) too). An EPUB or CBZ is never sent to the
browser whole: the server opens the archive and sends one entry at a time, with a size limit on
each. A PDF is sent as it is and drawn by pdf.js.

**EPUB pages are rebuilt, not shown.** A chapter is a web page written by a stranger. The browser
receives it as plain text, parses it into a document that runs and loads nothing, and builds a new
page from a list of allowed elements, attributes and typography properties. That page goes into a
frame that may not run scripts. The reader cuts it into pages from outside.

Two shorter ways were rejected. Showing the publisher's page in a sandboxed frame keeps scripts out
but not remote pictures, fonts or tracking, and needs the content security policy to allow frames
with a life of their own. A reading library would have to be trusted with hostile markup on the
app's own origin. Neither is worth keeping more of the publisher's design.

**Permission.** Reading needs access to the library, like listening. It doesn't need
*Download files*, which covers taking a copy of the file. As with listening, someone determined can
save what their browser shows. The routes for Audiobookshelf apps are unchanged: there, an ebook is
a file download.

**Position.** Kept in its own table, apart from listening positions, so the routes for apps that
speak of seconds are untouched. The rule between devices is that of [ADR 0006](0006-progress.md):
the newest action wins. A place is `chapter:character` in an EPUB, which holds when the text size
or screen changes, and a page number in a PDF or comic. A fraction of the whole is stored with it
for lists and progress bars, and reaching the end finishes the book.

**Consequences.**

- Publisher fonts, colours and layout are largely dropped. Fixed-layout books, MathML and drawings
  made in SVG don't come through.
- Protected books are refused. Obfuscated fonts don't count, as no fonts are loaded.
- The app API now exchanges [reading places](../abs-compatibility/README.md#reading-places).
  The browser estimates an EPUB position from the fraction read. Importing exact positions
  from Audiobookshelf backups remains unsupported.
- No character maps or standard fonts are shipped with the PDF reader, so a PDF that relies on the
  viewer for them may show wrong or missing text.
- CBR came later, in [ADR 0029](0029-cbr.md).

## Added on review

- Eight parts of books are unpacked and sent at a time, and a send that takes two minutes is cut off.
- A chapter may show 500 pictures, since each is a request.
- The number of entries an archive claims is checked before it is parsed.
- The PDF worker's script is served with its own content security policy.
