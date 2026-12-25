# 0038: The home page and recommendations

**Decision.** Each account arranges its own home page: the order of the sections and which are
hidden. It is kept on the server, so it follows the person between browsers. A section with nothing
in it is not drawn. Recommendations are worked out by the server from the account's own listening
and reading and the library's details. No outside service is asked and nothing is sent anywhere.

**Sections.** Continue, your collection, also started, next in your series, recommended, new
podcast episodes, recently added, favourite authors and narrators, your lists, and shelves by
library or format.

**Next in a series.** The first book you can open, and have not started, after the furthest one you
have finished. Nothing is suggested while you are in the middle of a later one. Books without a
number have no place in a series.

**Recommendations.** Books you have not started that share something with your latest 200. A shared
series counts 8, author 4, narrator 3 and genre 1 (two genres at most), each times how many of your
books have it, counting a finished one twice, up to 4. At most four books are suggested for the same
reason. Each says what it shares and with which of your books. A narrator counts only if you took up
that narrator's recording.

**Favourites** are the authors and narrators of most of the books you have started or finished, with
the real counts. There is no button to mark a favourite.

**New episodes** are those published in the last 30 days that you have not started.

**Your lists** are your playlists and the smart collections only you see.

**Access.** Every book, both yours and suggested, comes from a query limited by the same scope as
every other list (`push_scope`), so a library taken away disappears from suggestions, reasons,
counts and favourites at once. Layouts are only ever the signed-in account's. API keys may read
these; a read-only key can't change the layout.

**Not covered.** Nothing learns from what you dismiss, and there is no "not interested" button.
Recommendations are computed on each visit to the home page, which reads every book that shares a
genre with yours; a very large library with broad genres may want this cached.
