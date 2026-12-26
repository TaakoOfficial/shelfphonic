# User and administrator guide

## Organising your files

Tags inside audiobooks and details inside EPUBs come first. A PDF that is a book by itself is
described by its title and author too, though PDFs often lack good ones; correct them with
**Edit details**. Shelfphonic uses folder names
for whatever they leave out:

```text
Terry Pratchett/                      author
  Discworld/                          series (optional)
    05 - Sourcery (1988) {Nigel Planer}/
      01.mp3                          number, title, year and narrator
      02.mp3
      cover.jpg
Mary Shelley/
  Frankenstein.m4b                    one file can be a whole book
  Frankenstein.epub                   same name: the same book
```

- A folder of audio tracks is one book. `CD 1` and `Disc 2` folders inside it belong to it.
- Tracks follow their track numbers if every track has a different one, otherwise their
  file names.
- Audio lying directly in a library's top folder is one book per file.
- An ebook beside an audiobook's tracks becomes a second edition of that book.
- A book keeps its place in Shelfphonic when you move or rename its files.
- A book that is nothing but PDFs, and has no picture in its folder, gets a picture of its first
  page as its cover. That needs Poppler's `pdftoppm` on the server; the container image has it.
  A PDF locked with a password gets none. The picture is not drawn again if the file later changes,
  and never replaces a cover the book already has. After installing Poppler on a server that had
  none, use **Read every file again** for each library.

### Calibre libraries

Point a library at your Calibre library folder, the one holding `metadata.db`. Titles, authors,
series, tags, descriptions, publishers, ISBN and Amazon identifiers and covers come from the
`metadata.opf` and `cover.jpg` that Calibre keeps beside each book. Every format of a book is one
book here. Shelfphonic never writes to the folder.

- A change made in Calibre arrives with the next scan. Calibre writes `metadata.opf` a little
  after the change, so a scan straight away may not see it yet.
- Fields you edit in Shelfphonic stay as you edited them.
- Columns you added to Calibre yourself, ratings, the extra files in `data` folders and
  Calibre's bin are not read.

## Files in an S3 bucket

A library's folder can be in a bucket of Amazon S3 or a server that speaks the same protocol.
Choose **In an S3 bucket** when adding a library, or **Add a folder in an S3 bucket** under its
**Options**. Shelfphonic only reads, so give it keys that can only read and list.

- A server on your own network has to be allowed first with
  [`SHELFPHONIC_OUTBOUND_ALLOW`](configuration/README.md).
- A scan reads only the parts of an audiobook that describe it, and of other files only the ends.
  EPUBs and cover images are downloaded whole.
- Playing and downloading fetch only what is asked for. Converting audio fetches the whole file
  first, so it can take a while to start.
- Changes in a bucket aren't noticed by themselves. Set **Look for changes** or choose **Scan now**.
- If the bucket can't be reached, nothing is marked missing. A book whose files can't be fetched,
  for example with keys that may list but not read, is left as it was and the scan says so.
- A single file larger than the cache (`SHELFPHONIC_CACHE_MB`, 10 GB unless changed) can't be
  converted, and an EPUB that large can't be scanned.

## Files on a WebDAV server

A library's folder can be on a server that offers WebDAV, as many NAS devices and file services
do. Choose **On a WebDAV server** when adding a library, or **Add a folder on a WebDAV server**
under its **Options**.

- Give the address of the folder itself, such as `https://cloud.example.com/dav/books`. If the
  server redirects, enter the address it redirects to.
- Use an account or app password that can only read. It is stored encrypted and not shown again.
  **Change sign-in** replaces it, after checking that the new one works.
- A password is only sent over `http://` to a network listed in `SHELFPHONIC_OUTBOUND_ALLOW`.
  A server on your own network has to be listed there in any case.
- Basic authentication is used. A server that only offers Digest can't be used.
- Changes aren't noticed by themselves. Set **Look for changes** or choose **Scan now**.
- A server that can't send part of a file works, but the first play or scan of a file downloads
  all of it into the cache.

## When a server or bucket keeps failing

Nothing is marked missing or removed because storage can't be reached. After several failures
in a row, on different files or on the folder itself, a bucket or WebDAV folder is left alone for a while, so that players and scans don't
wait on it again and again. The library settings say so and why. It is tried again by itself,
and **Scan now** tries it at once.

## Correcting a book

Open the book and choose **Edit details**. Your files don't change. Scans leave alone every
field you have edited, and the page lists which those are. You can hand a field back to
your files there too.

To bring together an audiobook and ebook that landed apart, use **Combine with another book**
on the same page. Editions that were grouped by mistake can be separated there.

You need the *Edit book details* permission.

### Audiobook tools

On an audiobook's page, **Audiobook tools** opens one of its audiobook editions. You need the
*Edit book details* permission. Your own files are only read, never changed or removed.

- **Report** lists chapters that are missing, overlap or run past the end, and files that appear
  twice. **Check the files** reads every file to the end, to find damage and exact doubles.
- **Chapters** can be renamed, retimed, added and removed. Times count from the start of the book,
  such as `1:02:03`. Leave an end empty to run up to the next chapter.
- **Track order** moves tracks up and down; their chapters move with them. So do everyone's places,
  bookmarks and listening history, which keep pointing at the same audio. The same happens when a
  scan finds tracks added, removed or merged into one file, though a place in audio that is gone
  can only be estimated.
- Saved chapters and order are kept through later scans. **Restore from the files** undoes them.
- **Combine into one M4B** makes a single file with chapters, details and the cover. The audio is
  encoded again. **Even out the loudness** brings the book as a whole to a usual level for spoken
  audio. It reads the book twice, so it takes longer. Differences between tracks mostly stay.
- **Write details into copies** keeps each track's audio as it is and writes details, chapters and
  the cover into a copy of it. Ogg, Opus and WAV copies get no cover. Nothing can be written into
  WMA files; combine those into an M4B instead.

Save your edits before making files. Large books take a while: **Recent work** shows how far a job
is and lets you cancel it. New files go to a folder named after the author and title in the
[output folder](configuration/README.md#output-folder), and nothing there is ever replaced. You can
download them if you also have *Download files*. **Delete these files** removes what a job made; your
own files, and anything you added to that folder yourself, stay.

Administrators see everything that was made, including files of books that have since been removed,
under **Settings, Made files**, with the space it takes, and can delete it there.

### Looking up details

Shelfphonic can search for a book in three places. Each is off until an administrator turns it on
under **Settings, Libraries**, because a search sends the book's title and author to an outside
service.

| Source | Good for | Covers | Age ratings |
| --- | --- | --- | --- |
| [Open Library](https://openlibrary.org) | Most books | Yes | No |
| [Deutsche Nationalbibliothek](https://www.dnb.de) | German-language books | No | The publisher's recommended age |
| [Library of Congress](https://catalog.loc.gov) | Books published in the United States | No | For some children's books |

The two catalogues list editions, so their year is that of the earliest edition found, not
necessarily of first publication, and is not ticked for you. The Library of Congress allows ten
searches a minute, so it is slow.

On **Edit details**, under **Look up details**, pick the source under **Look in** if there is more
than one, adjust the title and author if needed and search. [Plugins](#plugins) that give details
of books are listed there too, also while the three above are off. Choose **Compare** on a result
to see what differs: title, subtitle, authors, year, genres, description and cover. Empty fields
are ticked for you; tick others to replace them. Fields you edited by hand are marked and never ticked for you. What you take is kept
through later scans, as if you had typed it.

### Looking up many books

Open **Library** and choose **Look up many books** to do a whole library's books that lack a
description, cover, year, genre or author. To choose books yourself, choose **Pick books**, tick
them, then **Look up picked books**. If there is more than one, choose the source under **Look in**:
one that is turned on, or a plugin that may be asked about many books. Each book's title and first
author are sent to it. One lookup uses one source. To try another on what was not found, discard
the lookup when you are done and start a new one.

Books are looked up one at a time, slowly, so that the service is not overloaded: allow a few
seconds each, and at most 500 books in one go. You can leave the page; it carries on, also after
the server restarts. **Stop looking** ends it and keeps what was found. Looking up a single book
still works meanwhile.

Under **To review**, open **Compare and choose** on a book to see what differs, tick what to take
and choose **Use chosen details**, or **Skip** it. To take several at once, tick the books and
choose **Accept selected**. That fills only empty details. Covers accepted this way arrive one by
one. Nothing you edited by hand is ever changed, and your files are only read.

**Use certain matches without asking** is off unless you tick it. A match is certain only when
the title is the same (apart from capitals, accents and punctuation), it names exactly the same
authors, spelled the same way, no other result fits as well, and it wasn't first published after
the year your book gives. Such a match fills empty details; everything else waits for you. A
plugin's matches are never called certain or used without you: the box isn't offered for one.

#### Suggested age ratings

When a search or lookup of one of the two catalogues finds an age for a book with the same title
and author, it is kept as a suggestion. Plugins don't suggest ages. It limits nothing until an administrator accepts it, under **Settings, Libraries** or
on the book's **Edit details** page, where the source's own words are shown. Accepting rates the
book and keeps scans from changing that. Lowering an existing rating asks first. Remember that a
rating also shows the book to accounts whose limit allows that age but which don't see unrated
books. **Dismiss** removes a suggestion until the source gives another age.

The ages are publishers' and cataloguers' recommendations, not a check of what is in the book.

You have one lookup at a time. Finish reviewing it, or choose **Discard this lookup**, before
starting another. Books keep what was already applied.

Combining and writing copies need a system that can confine what FFmpeg writes (Linux 5.13 or
later). On an older one, an administrator can allow it by setting `SHELFPHONIC_TOOL_SANDBOX=false`,
which turns off all of FFmpeg's confinement. Keep the output folder outside your libraries: copies
do not carry a book's age rating.

## The home page

The home page carries on what you were listening to or reading, and below it shows:

- **Next in your series**: the book after the furthest one you have finished.
- **Recommended for you**: books you haven't started that share a series, author, narrator or genre
  with yours. Each says which.
- **New podcast episodes** of the last 30 days that you haven't started.
- **Favourite authors and narrators**: those of most of the books you have taken up.
- **Your lists**: your playlists and the smart collections only you see.

It also shows your collection, recently added books and a shelf for each library or format. A
section with nothing in it is left out. Everything comes from your own server and only from
libraries you can open.

Choose **Not interested** under a recommendation to stop it being suggested to you. **Undo** brings
it back straight away, and **Arrange** lists every book you have dismissed, each with **Suggest
again**. This changes nothing about the book, and nothing for other accounts.

Choose **Arrange** to move sections up and down or hide them, then **Save**. The arrangement belongs
to your account, so it is the same in every browser. **Use the usual layout** puts it back.

## Listening

Choose **Listen** on a book, or a chapter in its list. The player stays open while you look around.
Under the arrow on a phone, and always visible on a large screen, are the speed, a sleep timer and
the chapters. Headset and keyboard media keys work too.

Shelfphonic saves your place every ten seconds and whenever you pause or jump. The latest thing you
did counts, on whichever device, so going back is never undone. If the connection drops, your
place is kept in the browser and sent when it returns. The last half minute counts as finished.

To keep a place, choose the bookmark button in the player, name it and choose **Add**. It is
marked where you were when you opened the panel. Choose a bookmark to go there. Bookmarks are
yours alone, belong to one recording, and are the same ones phone apps show. Without a connection
you can see, make, rename and remove them in a book [kept on the device](#without-a-connection);
they are sent when the connection returns. A removal made later than an offline change stays, and
if two devices named the same second, both names are kept.

**Settings, Listening history** shows how long you listened each day, and to what, here and in
apps. Only you can see it. Time is counted by the clock, so half an hour at double speed is half
an hour. A break of more than ten minutes starts a new entry, and less than a second isn't kept.

If your browser can't play a file, the server converts it to MP3 as you listen, from the place
you're at. Jumping takes a moment longer then. Nothing extra is stored, and the file is never
changed. If converting fails too, or too many are being converted at once, the player says so and
offers the file. Apps and downloads always get the original.

The same goes for a podcast episode the browser can't play, whether or not the server has
downloaded it, though video is not converted. Without a copy the server reads the publisher's file
as it converts, so the publisher's server must be able to send parts of a file, and the file must
be within the size allowed for a download.

**WMA.** No browser or phone plays Windows Media Audio, so these files are converted from the start,
in the browser and in apps, and need converting to be turned on. They can't be kept in the browser
for playing without a connection. Files with copy protection (DRM), as older shops and library
lending sold them, can be listed but not played.

A book in several files can be downloaded in one go: open its list of files and choose **Download
all as one ZIP**. It is made while it is sent, so the browser can't say how long it will take, and
a download that breaks off has to be started again. Four can run at once.

Listening doesn't need the *Download files* permission. That setting removes the download buttons,
but it can't stop a determined listener from saving what their browser plays.

### What plays next

**Add to queue**, on an audiobook or a podcast episode, lines it up. When what you're hearing ends,
the queue plays in order. Open **Play queue**, in the sidebar, in the player or on the home page,
to play something at once, move it, remove it or clear the queue. The queue belongs to your account
on this device only: other devices and apps don't see it, and signing out from your account page
removes it. For an order that lasts and follows you, make a playlist.

With nothing in the queue or left in a playlist, an audiobook that belongs to a series is followed
by the next number in it that you can listen to. The player names it and waits ten seconds: choose
**Play now** or **Don't play**. A book without a number in the series is followed by nothing. A
sleep timer that has run out, or set to the end of the chapter, stops there too. Without a
connection only books kept on the device are used, and only the very next number.

### Coming back after a pause

Playing again goes back a little: 5 seconds after a minute, 10 after ten minutes, 20 after an hour
and 30 after a day. This doesn't move your saved place back until you choose one yourself.

Both the series and the step back can be switched off on the **Play queue** page, under
**Playback on this device**.

## Reading

Choose **Read** on a book to open an EPUB, MOBI, AZW3, FB2 (zipped too), PDF or comic. Turn pages with the arrows at the
bottom, the arrow keys, Page Up and Page Down or the space bar, or by tapping the sides of the page
or swiping. The slider goes anywhere in the book, and books with a table of contents have it at the
top.

The settings button chooses a light, sepia or dark page. PDFs and comics can fill the width of the
screen, and comics can show two pages side by side or read right to left. These choices stay on the
device.

Your place is saved as you read and shared between your devices, with the same rule as listening:
the latest thing you did counts. Books you have started are under **Continue reading** on the home
page. Reaching the end marks a book finished, and you can also mark it read or unread on its page.

Books are shown in Shelfphonic's own typography: publishers' fonts, colours and most of their
layout are left out, and books can't run code or fetch anything from the internet. Books protected
by their seller can't be opened. Comics can be CBZ, CBR or CB7. In a "solid" CBR made
with RAR 4 only one page can be unpacked; packing it again, not solid, fixes it. A CB7 must be
packed with LZMA or LZMA2, which 7-Zip uses by default. Pages near the end of a large solid CB7
take a moment longer to appear. Like listening, reading doesn't need
the *Download files* permission. [Keeping a copy](#without-a-connection) to read without a
connection does.

### How the page looks

Books of running text (EPUB, MOBI, AZW3 and FB2) have more under the settings button:

- **Layout**: **Pages**, or **Scrolling**, where the whole book is one text that runs on from
  chapter to chapter. Scroll by dragging, with the mouse wheel, the arrow keys, Page Up and Page
  Down, the space bar or the buttons at the bottom. Your place, highlights and contents work the
  same in both.
- **Text size**, **line spacing** and **margins**.
- **Font**: serif, sans-serif, monospace or one of your own.

These choices stay on the device.

To use your own font, choose **Add a font** and pick a TrueType (`.ttf`), OpenType (`.otf`),
WOFF or WOFF2 file of 5 MB at most. You can keep ten. They are yours alone,
kept on the server, so they are there on your other devices, and you remove them in the same place.
A font you have used on a device also works there without a connection. Check that the font's
licence allows this use.

### Highlights, notes and bookmarks

In a book of running text (EPUB, MOBI, AZW3 or FB2), select some words and choose one of the four
colours, or **Add note**. With a keyboard or screen reader, open **Notes and highlights** at the
top, choose **Highlight a sentence**, pick one from the page, and choose a colour. **Bookmark this
page** is in the same list. PDFs work the same way, a page at a time; a scanned page without text
has no words to select. Comics have page bookmarks only, under **Bookmarks**.

The list is in the order of the book. From it, **Go to** jumps to a place, and you can write or
change a note, change a highlight's colour, or remove it. Pressing a highlight in the text opens
it in the list. **Export as** saves the book's list as a Markdown or JSON file.

Only you can see them, and only while you have access to the book's library. They follow the book
when its files are moved or replaced. If a new file no longer has the highlighted words, the list
keeps your note and the quote and says the passage can't be found. Removing a missing book from
the library removes them too.

**Notes**, in the sidebar, or **Notes and highlights** at the top of **Lists**, shows highlights,
notes and ebook bookmarks from all your books, newest first. Search the words of a passage, note or
title, show only highlights, notes or bookmarks, or one colour, and choose **Go to** to open the
book there. Audiobook bookmarks stay in the player. This list needs a connection.

Without a connection, you can still add, change and remove them in a
[kept copy](#without-a-connection). They are saved in this browser, marked **Waiting to be sent**,
and sent when the connection returns. If another device changed the same note meanwhile, both
texts are kept. A note that another device changed isn't removed by an older removal. If something
was removed elsewhere, your change to it isn't saved, and the app shows you what you had written
until you choose **Dismiss**. Changes not yet sent stay in the browser even if you sign out, and go
when you next sign in there.

## Podcasts

**Podcasts** lists what the server is subscribed to. Everyone with an account sees all of them.
Adding and looking after them needs the *Add podcasts and download episodes* permission, which an
administrator always has and can give to others under **Settings, People**.

Choose **Add a podcast** and paste the feed address, the one that usually ends in `.xml`, `.rss` or
`/feed`. To bring many at once, choose **Import OPML** with a file exported from another podcast
app; their episodes appear as each feed is read. **Export OPML** gives you the list back. That file
holds the feed addresses, and some are private.

Open a podcast to see its episodes and their notes, and play one. It is passed through your server,
so the podcast's host sees the server, not you. Your place and what you have played are your own,
follow the same rule as for books, and show under **Continue listening** and in the listening
history. Mark an episode played or not played with its button. Playing needs a connection, unless
you have [kept the episode](#without-a-connection) on your device.

**Download to server** keeps a copy in the data folder, so it plays even if the publisher removes
it. Each podcast can also download new episodes by itself, and keep only the newest few of those;
copies you asked for are not removed. All downloads together are limited to 10 GB and one episode to
500 MB unless you [change that](configuration/README.md). A failed download says why, and you can
ask again.

Feeds are read again every hour. **Refresh now** reads one at once, and a podcast that can't be read
says why on its page. A feed on your own network needs its address in
[`SHELFPHONIC_PODCAST_ALLOW`](configuration/README.md).

**Remove podcast** deletes its episodes, downloads, and everyone's places and history in them.
Downloaded episodes are not in database backups.

An episode that comes only as video (MP4 or WebM) is marked **Video** and plays with its picture
above the player. **Hide video** keeps the sound going, and **Full screen** fills the screen. Where
a feed offers both, the audio is taken. Video files are large: the download limits apply to them
too. A browser that can't decode a video can't play it, because video is not converted. Phone apps are
offered podcasts as a library of their own, but this has not been tried with any app.

### Reading along

Some EPUB books hold their own narration, with the time each sentence is read (EPUB 3 "media
overlays"). Those have a **Read along** button, the headphones at the top. It opens a second bar
with play and pause, previous and next sentence, a slider over the sentences of the chapter and the
speed, which is the same one as for audiobooks. The sentence being read is highlighted, and the
pages turn or the text scrolls with it, on into the following chapters. Chapters without narration
are passed over.

- **Play** starts from the page you are on. Press or tap any sentence to play from there.
- Turn away while it plays and the text stays where you put it; **Back to the narration** returns.
- By keyboard, the bar's buttons and slider work as usual, and the arrow keys and Page Up and
  Page Down still turn pages.
- Your place is saved as it reads, so you can carry on from the sentence on another device.

Read along only ever uses timings the book itself holds. It can't line up an ordinary ebook with a
separate audiobook. It needs a connection, also for a book kept on the device, and listening this
way isn't counted in your statistics or reading time. Protected books stay closed.

## Without a connection

Choose **Keep on this device** on a book or a podcast episode to hold a copy in this browser. It
needs the *Download files* permission, since it is taking a copy. A download can be paused,
resumed and cancelled. It stops if you close the tab, and carries on when you choose **Resume**; if
the connection drops it carries on by itself.

**On this device**, the icon at the top, lists what is kept, how big it is and how much space this
browser allows. Play or read from there, or remove one or all.

When the server can't be reached the app opens on that page. What is kept plays and reads as usual,
and so does what is kept and [queued](#what-plays-next).
Your places and listening are saved and sent when the connection returns, and the latest thing you
did still counts, on whichever device. [Highlights, notes and bookmarks](#highlights-notes-and-bookmarks)
can be changed too. Anything not kept needs the server: a book already playing
carries on as far as your browser has loaded it.

The copies are yours alone in this browser:

- **Signing out removes them**, and so does your sign-in ending or someone else signing in.
- If you lose access to a book's library, or the *Download files* permission, the copy is removed
  the next time the app reaches the server, and the page says so.

Your browser may still delete what is kept when the device is short of space, or when you clear its
site data. The page says so if part of a copy is missing. A private window usually can't keep
anything. A copy isn't updated if the file on the server changes: remove it and keep it again.

All of this needs HTTPS, unless you use the computer running Shelfphonic. It has been tried in
Chromium, not yet in Safari or Firefox or on a real phone.

## Playlists and collections

Choose **Add to a list** on a book. A **playlist** is yours alone. A **collection** is seen by
everyone with the library, and making or changing one needs the *Edit book details* permission.

Under **Lists**, open one to rename it, change the order, take books off or delete it. **Play**
starts the first audiobook you haven't finished and carries on down the list, after anything in
your [queue](#what-plays-next). A sleep timer set to the end of the chapter stops at the end of the
book. Deleting a list leaves the books.

A list holds books from one library.

## Smart collections

A smart collection is a set of rules instead of a list of books: whatever matches when you look is
in it. Under **Lists**, choose **New smart collection**, pick a library and add conditions on the
author, narrator, series, genre, format, language, year published, date added or your progress.
Books must match all of them, or any of them, as you choose. A group counts as one condition, so
you can ask for “not finished, and either Gothic or added in the last 30 days”. **Show matches**
tries the rules before you save.

Names are matched whole, ignoring capitals and punctuation. A language is compared with what the
book's details say, such as `en`.

It is yours alone unless you tick **Show to everyone with the library**, which needs the *Edit
book details* permission. Rules about progress use the progress of whoever is looking, so people
can see different books in the same collection. Phone apps are offered up to ten smart
collections, each with its first 50 books, and can't change them.

## Searching

Search looks in titles, subtitles, people, series, publishers, genres, ISBNs and ASINs, ignores
accents, and accepts the start of a word. When that finds fewer than five books, words that look
misspelled are also matched against close spellings, and the page says so. Books matching what you
typed come first. Words of three letters or fewer and numbers are never corrected, and neither is
a half-typed word with a mistake in it.

## Statistics

The chart button at the top opens your own numbers; nobody else can see them.

- **Time listened**, by day, week (from Monday) or month, from audiobooks played here or in apps.
- **Time read**, from books read in this web reader. It counts the time between one thing you do in
  the book and the next (turning a page, scrolling, tapping or pressing a key), if they are no more
  than three minutes apart and the tab is the one in front. A book left open adds nothing, and nor
  does the time after your last action. So it can be a little less than you really read, for
  instance if one page takes you more than three minutes. Reading in the mobile app, in other
  apps or on an e-reader is not counted.
- **Streaks**: days in a row with at least a minute of listening. The current one isn't broken
  until a whole day passes without any.
- **Books finished**, listened to or read. A book counts once. Marking it unfinished takes it off.
- **Top authors and narrators** by time listened. A book with two of them counts for both.

Removing a book's record for good, such as when clearing missing books, removes its time from
these numbers.

### Goals

At the top of the statistics page, **Set a goal** takes a number of books to finish each year and
minutes to listen or to read each day, any of them. Leave a field empty for no goal. Only you see
them.

- A book counts in the year you first finished it, whether you read it, heard it or marked it as
  finished.
- A daily goal says on how many of the last seven days you reached today's goal. The reading goal
  also shows your streak: days in a row with that much reading, today not breaking it until the day
  is over. Past days are measured against today's goal.
- Listening counts towards the listening goal only, and reading towards the reading goal only.

## Moving from Audiobookshelf

1. Add your audiobook folders as libraries here, and let the scan finish.
2. In Audiobookshelf, open **Settings, Backups**, create a backup and download it.
3. Here, open **Settings, Import** and choose that file.
4. Look through what the import would do. For each person, choose a new account, an account that is
   already here, or to skip them. Your own is probably one to add to your account here.
5. Choose **Import**.

Nothing changes until the last step, and nothing ever changes on the other server. You can import
again later: only what is new is added, and the most recent place in each book wins.

People sign in with the password they already had. Someone who used single sign-on, or had no
password, needs one from you under **People**.

| Comes over | Stays behind |
|---|---|
| Accounts, with their rights to download, edit and see libraries | Limits by tag or explicit content. Those accounts start turned off. |
| The place in each audiobook, and which are finished | Places in ebooks, and podcasts |
| Bookmarks and listening history | Lists with none of their books here, and playlists of people you skip |
| Collections and playlists | |
| | Details you edited in Audiobookshelf, and covers you chose there |

If a book isn't found, the report lists it. Books are recognised by their folder, or by ASIN, ISBN,
or title and author together with their length.

Backups from Audiobookshelf 2.3.0 up to 3.0.1 have been tried.

## Reading apps

E-reader apps that support OPDS catalogues can browse your libraries, search them and download
ebooks. No app has been tested yet, so one may not work as expected.

1. Open **Settings, Reading apps**, give the app or device a name, enter your account password and
   choose **Create**. The new password is shown once.
2. In the app, add an OPDS catalogue with the address on that page. It ends in `/opds`.
   If the app supports OPDS 2.0, you can use that address with `/v2` added.
3. Sign in with your username and the app password. Capitals and dashes don't matter.

The catalogue has recently added books, all books, authors, series, search, and each library on its
own. It lists ebooks only, with one download for every format you have of a book. It needs the
*Download files* permission, and shows only the libraries your account can see.

Make one password for each app, so that losing a device means revoking only its own. **Revoke**
stops it at once; books already downloaded stay on the device. Changing your account password
revokes all of them.

The app sends the password with every request, so use HTTPS for anything beyond a network you
trust. After ten wrong passwords from one place, the catalogue refuses it for ten minutes.

## KOReader progress sync

KOReader can keep your place with this server, so a book carries on where you left it in the web
app or on another device. It hasn't been tried on a real device yet.

1. Open **Settings, Reading apps**, choose **KOReader progress sync**, name the device, enter your
   account password and choose **Create**. Type the password exactly as shown.
2. In KOReader, open a book and find **Progress sync** in the menu. Set **Custom sync server** to
   the address on the settings page. It ends in `/kosync`.
3. Choose **Login**, not Register, with your username and that password.
4. Leave **Document matching method** on **Binary**. Use **Filename** only if the device's copies
   differ from the server's files, and then only books with a name of their own are matched.

Push and pull from KOReader's menu, or turn on its automatic sync.

- The server needs a little while after the first password to identify your books.
- PDF and comic pages carry over exactly. In an EPUB, going from KOReader to the web app lands in
  the same chapter, near the same point. Going the other way, KOReader jumps to about as far
  through the book.
- The newest place wins. KOReader doesn't say when you read, so a place saved offline counts from
  when it arrives. Sending the same place again changes nothing.
- A book the server doesn't have still syncs between your KOReader devices.
- Use HTTPS beyond a network you trust. **Revoke** the password to stop a device.

Kobo's built-in sync is not supported; [why](decisions/0021-koreader-sync.md#kobo).

## Phone apps

Support for Audiobookshelf apps is experimental, and none has been tested on a phone yet. To try
one, enter Shelfphonic's address as the server and sign in with your Shelfphonic account.
Podcasts, audio converted for a device that can't play a file, smart collections and how far you
have read are offered to apps too, though no app has been seen using them.
[What works and what doesn't](abs-compatibility/README.md).

## Mobile app

Shelfphonic's own app for Android and iOS is new. **It has not been run on a real phone.** On an
Android emulator and an iPhone simulator it signs in, browses, searches, plays, downloads, plays the
download and signs out. What you hear, the lock screen, calls, ebooks and podcasts have not been
tried on either. It is not in any app store. The
[mobile workflow](../.github/workflows/mobile.yml) is set up to build a debug APK for Android; an
iPhone needs you to build and sign it yourself. See [`mobile/`](../mobile/README.md).

**Adding your server.** Type its address. `https://` is assumed. Without HTTPS the app refuses
addresses on the internet, and for one on your home network asks first, because your password,
your sign-in and what you listen to would travel in the open. Without HTTPS the app also checks
that your server is the one answering before it sends your sign-in, so away from home it sends
nothing and says why. That check does not stop someone who watched you sign in or who can pass
traffic on to your server, so use HTTPS if you can. A certificate your phone doesn't trust is refused. Then sign in with
your username and password, and a code if you use [two-step sign-in](#two-step-sign-in). Accounts
that only sign in with a passkey or a provider can't use the app.

**Listening.** Pick up a book from **Continue listening** or find one by searching. The player has
chapters, speeds from 0.75 to 3, skipping 15 seconds back and 30 forward, and a sleep timer by
time or to the end of the chapter. It is meant to keep playing with the screen off, with controls on
the lock screen and in the notification. Your place is saved every ten seconds and on pause. Without
a connection it is kept on the phone and sent later, and the latest thing you did counts, on
whichever device, as in the browser.

**Android Auto.** In the app, open **Account** and turn on **Android Auto**. The car then shows
**Continue**, **Downloaded** and **Library**, a search and the chapters of what is playing, and you
can say "play *title* on Shelfphonic". Long libraries are split into numbered ranges by title.
Downloaded books play without a connection. The app need not be open. While the switch is on, other
apps on your phone can also see your books' titles, authors and covers, and start them; they are
never given your password, sign-in or server address. It is off again after signing out. If the car
says to sign in or to turn it on, do that on the phone while parked.

**This has not been tried in a car or with Google's Desktop Head Unit.** An app that isn't from the
Play Store also has to be allowed in Android Auto: in its settings, tap **Version** ten times, then
turn on **Unknown sources** in the developer settings in its menu. On Android 12 and older the car may show
no 15 and 30 second skip buttons. There is no CarPlay: it needs an entitlement from Apple that this
project does not have.

**If the server refuses your sign-in without HTTPS,** the app keeps it, since the refusal could
have come from someone else. Choose **Sign in again** if you ended the sign-in yourself; your
downloads stay.

**Downloading.** With the *Download files* permission, choose **Download** on a book. Books under
**Downloads** play without a connection. A download stops if the system closes the app; choose
**Resume** to carry on. Signing out removes the copies, and so does another account signing in. If
you lose the permission or access to a book, it is removed the next time the app reaches the
server. If your sign-in ends (after 30 days unused, or ended from another device), the copies stay
but can't be opened until you sign in again. Signing in to the same account by another address
keeps them. On an iPhone they are included in iCloud backups.

**Bookmarks, lists and the queue.** The player keeps bookmarks, as in the browser. **Lists** shows
your playlists and the library's collections; **Add to a list** and **Add to queue** are on each
book. The queue stays on the phone. When something ends, the queue comes first, then the rest of
the list you started from, then the next book of the series after a ten-second notice, which can be
turned off under **Account**. After a long pause listening steps back a little, which can be turned
off there too. Time spent listening counts in your history and statistics, including time heard
without a connection.

**Podcasts.** The **Podcasts** tab has what you left part way and every podcast the server follows.
Open an episode to play it, queue it, read its notes or download it. Video episodes play sound
only. Podcasts are added in the web app.

**Formats your phone can't play.** WMA, and OGG or Opus on an iPhone, are converted by the server
as you listen. If converting is turned off, the app says so. These can't be downloaded to that
phone.

**Reading.** Choose **Read** on a book. EPUB and the other formats the web reader opens, PDF and
comics all work, your place is shared with the web reader, and a downloaded ebook reads without a
connection. EPUB is shown in the app's own plain style: the book's fonts and layout are not used,
links that lead out of the book do nothing, and there are no highlights or search.

Not in the app yet: CarPlay, highlights, passkeys and signing in with a provider.

## Libraries

Under **Settings, Libraries**, a library is a name and one or more folders. *Look for changes*
sets how often it is scanned.

Folders are also watched. About half a minute after files stop changing, the library is scanned by
itself. Network shares often don't report changes, and neither do folders changed from Windows
while the server runs in Docker or WSL, so keep a schedule for those. Changes made while the
server was stopped wait for the next scan too.

- **Scan now** reads only new and changed files.
- **Read every file again** also picks up covers and details that were skipped before.
- **Missing books.** When a file disappears, its book stays, marked as missing, with your
  corrections. If the file comes back, so does the book. **Forget missing books** removes them
  for good.
- **Unavailable folders.** If a folder can't be opened, or is suddenly empty, the scan stops
  and changes nothing. That is what a disconnected drive looks like. If you did remove
  everything, **Activity** offers to scan again and accept it.

Deleting a library removes its records, never your files.

## Adding free books

Shelfphonic can fetch books from three outside services. All are off until an administrator turns
them on under **Settings, Content sources**.

| Source | What you can find | Searching |
| --- | --- | --- |
| [Project Gutenberg](https://www.gutenberg.org) | Ebooks that are free in the United States | Words from the title or author |
| [Standard Ebooks](https://standardebooks.org) | Only its newest releases; the rest of its catalogue is for its supporters | Words among the newest releases |
| [LibriVox](https://librivox.org) | Public domain audiobooks read by volunteers | The start of a title, or an author's whole family name |

Under the same page, give each library that should take added books a folder: one it already has,
one inside it, or a new one on the server, which becomes part of the library. The server must be
able to write there. In the Docker setup the books folder is read-only; mount a second, writable
folder for added books.

Then use **Add books** in the top bar (on a phone, the button on the **Library** page): choose a
source and a library, search or leave the box empty to browse the newest, and choose **Add**. The
list below shows each book's progress and why one failed. Cancelling leaves nothing behind.
Clearing a finished entry keeps the book.

Each book gets a new folder, `Author/Title (Source)`. Files you already have are never changed.
Accounts other than administrators need the *Add free books* permission under **People**.

The first Project Gutenberg search fetches its whole catalogue, which can take a minute. To stay
within what the services ask, the server fetches one book at a time, at most 100 a day from each
ebook source and 50 from LibriVox, and each person other than an administrator can add a
quarter of that. Whether a book is free to copy depends on where you live.

## Asking for a book

Anyone signed in can ask for a book that isn't here: **Requests** in the top bar (on a phone, the
button on the **Library** page), or **ask for it** under a search that found nothing. Give the
title, the author and whether you want an ebook or an audiobook; a note can name an edition or a
narrator. The page shows what is still waiting, what was declined and why, and what was fulfilled,
with a link to the book where there is one. **Withdraw** takes a waiting request back; **Clear**
removes an answered one. You can have 20 waiting.

When a request of yours is answered, the **Requests** button shows a number, and the answer is
marked **New** the first time you look. You can also [be told by email](#email).

Administrators see everyone's requests, and the number waiting on the **Requests** button.

- **Mark fulfilled** searches the libraries of the person who asked for a book in their format.
  Link it, or mark the request fulfilled without a link.
- **Decline** asks for a reason, which the person sees.
- **Search free sources** appears when a [source of free books](#adding-free-books) with that
  format is on. It opens **Add books** and searches for the title. Adding the book does not answer
  the request: go back and mark it fulfilled.

Nothing is searched for or downloaded by itself. Whoever asked is mailed only if they chose that.

## Activity

Shows every scan. A scan can be paused, resumed or cancelled; books already read are kept.
Files that couldn't be read are counted here, and the book's page says what is wrong with
each.

Administrators also have **Activity, Server**, which updates every few seconds:

- **Playing now**: the account, the app or browser, the device where an app names it, the format,
  whether it is converted, where the file comes from, its bit rate and how fast it is being sent.
  Titles are not shown. Something that hasn't been heard of for two minutes drops off.
- **Bandwidth sent** now and at its peak, and the **machine**: uptime, processor, memory and disks.
- **Storage**: whether each library folder, bucket or WebDAV server answers and how quickly, asked
  at most once a minute while the page is open, and the cache of remote files.
- **Background work**, **database** engine, speed and size, **stream errors** and **failed requests**.

Only what was measured is shown. "Not measured" means the system gave no answer. In a container,
processor and memory are those of the whole host; on Linux, a lower processor or memory limit of
the container is shown beside them. A bandwidth peak is the fastest five seconds.
The record of traffic and failures is kept for
[`SHELFPHONIC_HISTORY_DAYS`](configuration/README.md) days and names no account, book or address.

## People

Under **Settings, People**, each account can be allowed to download files, edit details, and
see all libraries or only some. Changes apply immediately. An administrator can do everything.

**Settings, Your account** changes your password and lists the devices you are signed in on.
Changing your password signs out the others and revokes your app passwords and API keys. Someone who
forgot theirs can [reset it by email](#forgotten-passwords), or needs an administrator to set a new one,
which also removes their email address until they add it again. If that is you, run `shelfphonic reset-password USERNAME`, or with Docker:

```sh
docker compose exec -it shelfphonic shelfphonic reset-password USERNAME
```

### Limits on an account

Under **Settings, People**, an account can also be given:

- **A last day.** After it, the account can't sign in, and what was signed in stops working: the
  web app, phone apps, reading apps, KOReader and API keys. Change or clear the date and they work
  again. The server always keeps one administrator who does not expire.
- **A number of things played at once**, counting audiobooks and podcast episodes. Starting one too
  many is refused until another is paused or closed. A player that vanishes is forgotten after two
  minutes. Downloads and offline copies are not counted, so turn off *Download files* if the limit
  should hold. Reading is not counted either.
- **A highest age rating.** Books rated above it are not there for that account: not in lists,
  search, series, authors, statistics, covers, files or apps. Books without a rating are hidden too,
  unless you allow them. Administrators can't be held to a rating, and podcasts have none.

A book's age rating is read from an EPUB's or comic's own details where they give one; audio
tagged as explicit, and MOBI or AZW3 books marked *Adult only*, count as 18. Online sources can
[suggest one](#suggested-age-ratings). Set or correct it under **Edit details**. After updating, run a
full scan so that books already in the library are read for ratings, and check what is left
unrated. [ADR 0037](decisions/0037-account-limits.md) says what these limits can't do.

## API keys

A key lets a script use Shelfphonic as you without knowing your password. Under **Settings, API
keys**, give it a name, choose whether it may only read and when it expires, and type your password
(and a code, if you use two-step sign-in). The key is shown once. The script sends it with each
request:

```sh
curl -H "Authorization: Bearer shp_…" https://books.example.com/api/v1/works
```

A key reaches libraries, books, podcasts, lists, requests and, for administrators, scans and
server information, never more than your account can. It can't manage people, passwords, ways of
signing in, imports, webhooks or other keys. The page shows when each was last used, and
**Revoke** ends one at once. A new password, turning on two-step sign-in, or turning the account
off ends them all. See [the API](api/README.md) for what there is to call.

## Webhooks

Administrators can have the server tell another program when something happens, under
**Settings, Webhooks**. Give a name and an address, and choose what to be told about: books added
by a scan, a scan finishing or failing, a book request made or answered, or a scheduled backup
failing. The signing secret is shown once. **Send test** tries the address straight away, and each
webhook shows how its last delivery went.

An address on your own network, or one that uses plain http, must be listed in
[`SHELFPHONIC_WEBHOOK_ALLOW`](configuration/README.md). A delivery that fails is tried twice more,
after 2 and then 10 seconds, and then given up. What is waiting is kept when the server restarts,
for up to a day. A receiver may occasionally get a delivery twice, for instance after a crash;
the `id` is the same both times.

Each delivery is a `POST` of JSON:

```json
{ "id": "…", "event": "request.created", "created_at": 1766577600000,
  "data": { "id": "…", "title": "Emma", "author": "Jane Austen", "kind": "ebook",
            "state": "open", "book_id": null } }
```

| Event | `data` |
| --- | --- |
| `books.added` | `library` (`id`, `name`), `count`, `books` (up to 50, each `id` and `title`) |
| `scan.finished` | `library`, `state` (`completed`, `failed` or `cancelled`), `progress` (counts) |
| `request.created`, `request.answered` | As above |
| `backup.failed`, `test` | Empty |

Check the signature before trusting a delivery. `X-Shelfphonic-Signature` is `sha256=` followed by
the HMAC-SHA-256, keyed with the whole secret, of the value of `X-Shelfphonic-Timestamp` (seconds),
a dot and the body exactly as received. Refuse old timestamps, and use `id` to skip a delivery you
have already handled. In Python:

```python
expected = "sha256=" + hmac.new(secret.encode(), f"{timestamp}.".encode() + body, "sha256").hexdigest()
hmac.compare_digest(expected, signature)
```

## Plugins

A plugin adds something the server does not do itself: another source of details or books, a
notification, a small automation, or a file format to export or import. It is a separate service
that you run, or that someone runs for you. None of its code runs inside Shelfphonic, and it has no
way to your files, accounts or database. It is sent only what you approve. It can keep that and
pass it on, so add only plugins you trust.

### Adding one

1. If the plugin is on your own network or uses plain http, list its address in
   [`SHELFPHONIC_PLUGIN_ALLOW`](configuration/README.md) and restart.
2. As an administrator, open **Settings, Plugins**, enter its address and choose **Read
   description**. Nothing is sent to it yet.
3. Read what it asks to do, then choose **Approve**.
4. Give the plugin the signing secret that is shown, the way its author describes. It is shown once;
   **New secret** replaces it.
5. Fill in its settings, if it has any, and choose **Send test**.

**Turn off** stops all requests to it. **Remove** deletes its settings and secret; books it added
stay. **Check for changes** reads its description again after the plugin was updated: if it now
asks for more, it stays off until you approve it again. A card shows how the last request went. A
plugin that fails five times in a row is left alone for a while; **Send test** tries it at once.

### Using it

| Kind | Where it appears |
| --- | --- |
| Details of books | **Look in**, under *Look up details* when editing a book. If it may, also **Look in**, under *Look up many books*; its matches always wait for you to look at them. No online source needs to be on. |
| Storage | **Settings, Libraries**: *From a storage plugin* when adding a library, or *Add a folder from a storage plugin* under a library's options. |
| Source of books | **Add books**, beside the other sources, for those who may add free books. Give the library a folder for added books under **Settings, Content sources**, as for [free books](#adding-free-books). |
| Notifications | Nothing to do: it is told as things happen. |
| Automation | **Run now**, or by itself. As far as you approved it, it can have a library scanned (once in ten minutes), the podcast feeds read again (once an hour) and the database backed up on the server (once a day). |
| Export | **Download**, on its card: the titles, authors, series, years and formats of your books, in the plugin's format. |
| Import | **Import a list of books**, on its card: choose a file, see which of its books are here, and make a playlist of them. |

Books on a storage plugin behave like books on a [WebDAV server](#files-on-a-webdav-server):
files are read as needed, copies are kept on disk, and while the plugin can't be reached the books
are kept, not marked missing. The server never writes to it. A plugin that holds a library can't
be removed until that folder or library is. Backups hold which plugin and folder a library uses,
not the files. A storage plugin sees which files you read, and when.

To try one, or write your own, see the [example plugin](../examples/plugins/shelf-folder) and the
[author guide](development/plugins.md).

## Email

With a mail server set up, people can send books to e-readers, choose to be told about things, and
reset a forgotten password. No real mail service or device has been tried yet.

### Setting up the mail server

Under **Settings, Mail server** (administrators), enter the SMTP server, the security it uses, the
port, a user name and password if it asks for them, and the address mail comes from. Then use
**Send test**, which tries the saved settings at once and shows what the server answered.

- Use **STARTTLS** (usually port 587) or **TLS** (usually 465). The certificate must be valid for
  the name you typed.
- **None** sends everything readably, and is only allowed to addresses listed in
  [`SHELFPHONIC_SMTP_ALLOW`](configuration/README.md). A server on your own network must be listed
  there whatever the security.
- **Largest book to send** is 25 MB unless you change it. Mail servers have limits of their own.
- Turning **Send email** off stops everything but the test, without forgetting the settings.

The password is stored encrypted and never shown again. Changing the server, port, security or
user name asks for it again.

A failure that may pass is tried twice more. Waiting mail and books are kept when the server
restarts: a password reset link for up to 30 minutes, an address code for an hour, and everything
else for a day. A crash can make a message arrive twice. A book the mail server was in the middle
of taking is not sent again by itself: **Sent lately** says it may or may not have arrived, and you
can send it once more.

### Your email address

Under **Settings, Email and e-readers**, type your address and your password, then the code that
arrives there. Only a confirmed address is used. There you also choose what to be told about:
a book you asked for being answered, or new podcast episodes (at most 20 messages a day). Nothing
is chosen to begin with.

Under **Language of email** choose English, Español, Français or Deutsch for what is sent to you
and your e-readers. The app itself is in English only.

### Mail that didn't arrive

If the mail server refuses an address when a message is sent, Shelfphonic notes it. A server can
also accept a message and report later, by mail to the sender, that it couldn't deliver it. To read
those reports, an administrator enters the IMAP server, user name, password and folder (usually
`INBOX`) of the sender's mailbox under **Settings, Mail server, Mailbox for bounce reports**. It is
read every five minutes, and **Read it now** tries it at once. Nothing there is changed.

An address that doesn't exist or is switched off is marked as not working, and nothing more is sent
to it, not even a password reset link, until it is cleared. Other failures, such as a full mailbox
or a message taken for spam, are listed but mail is still sent. You see your own addresses under
**Settings, Email and e-readers** and administrators see all under **Settings, Mail server**; both
can clear one.

Not every failure can be seen: some mail servers write reports in their own form, some services
report only on their own site, and a message put in a junk folder is not a bounce. No real mail
provider has been tried.

### Sending to a Kindle or other e-reader

Add the device's email address under **Settings, Email and e-readers** (up to five). On the page of
an ebook or comic that is a single file, **Send to …** then mails it. You need the *Download files*
permission. You can send 10 books an hour and 30 a day, three at a time, and removing a device stops what is
still waiting to go to it.

For a Kindle, the address is listed at Amazon under your devices, and the server's sender address
has to be on Amazon's approved list, or the book is dropped without a word. Kindle takes only EPUB
and PDF this way.

**Sent lately** shows each attempt. *Accepted by the mail server* is all Shelfphonic can know: it
doesn't learn whether the device got the book.

### Forgotten passwords

When email works and [`SHELFPHONIC_PUBLIC_URL`](configuration/README.md) is set, the sign-in page
has **Forgot your password?** Give your user name or email address. If an account with a confirmed
address matches, a link is mailed that works once, for 30 minutes. The page says the same whether or
not there is such an account.

With two-step sign-in on, the link also asks for a code from your authenticator, or a recovery
code. Setting the new password signs you out everywhere and removes your app passwords and API
keys. Disabled and expired accounts, and accounts that only sign in through a provider, can't be
reset this way.

## Hosted servers

A server that someone else runs for you works like any other. Whoever hosts it may give it
their own name, logo and colour, and may set limits. An administrator sees those under
**Activity**, then **Server**, as **Plan limits**, and can't change them.

| Limit | When it is reached |
| --- | --- |
| Accounts, libraries | No more can be added. |
| Storage | Uploads and downloads are refused, and a scan leaves new books out and says how many. Nothing is removed. |
| Transfer this month | Books and audio aren't sent until next month. Lists and settings still work, and a banner says why. |
| Transfer speed | Everyone shares it. |
| Conversions at once | A player that needs one is told the server is busy. |

A suspended server shows the host's message and support address and does nothing else. Your
books, accounts and places are kept. To run a server for others, see
[hosting](../hosting/README.md).

## Streaming nodes

Most servers don't need this. A streaming node is a second machine that sends the audio, for
when the server's own connection is slow or listeners are far from it. The server still decides
who may play what, holds progress and statistics, and can cut off what a node is sending.

A node needs the same audio files, at a place it can read: a shared drive or a copy. It gets no
accounts, no database and no passwords.

1. Give each node a token of its own, a long random value, and a host name of its own, such as
   `node1.books.example.com` beside `books.example.com`.
2. List the nodes in a [file on the server](configuration/README.md#streaming-nodes), set
   `SHELFPHONIC_NODES` to it and restart.
3. On each node run `shelfphonic node` with the server's address, the token and the folders.

With Compose on one computer, to try it: `docker-compose.nodes.yml` explains the two lines to
add to `.env`.

**Activity**, then **Server**, shows each node, whether it is in use and what it has sent. A
node that stops is left out within seconds and the others, or the server, take over. In a
browser, a book that was playing from a node that died can pause for half a minute before it
carries on.

What a node sends: audio from folders on a disk, to the web player and to apps that don't sign
in to each audio request with a header. Books, comics, covers, downloads, podcasts and files
kept in S3 or WebDAV come from the server. While a transfer rate limit is set, everything does.
Nothing is cached along the way, so a CDN in front of a node can only pass requests through.

## Two-step sign-in

Under **Settings, Your account**, **Set up** asks for your password and shows a QR code to scan
with an authenticator app, and a key to type if you can't scan it. Enter the six digits the app
shows to turn it on. Your other devices are signed out, and app passwords for reading apps and
API keys are removed, so make new ones afterwards.

You then get ten **recovery codes**. They are shown only once. Copy or download them and keep
them apart from your phone. Each signs you in once, typed where the authenticator code goes.
**New recovery codes** replaces them.

From then on, signing in asks for a code after your password. A code works once, so after signing
out and straight back in, wait for the next one. Five wrong codes lock authenticator codes for a
while, longer each time; recovery codes still work.

**Phone apps** have no box for a code. Type your password and, directly after it with nothing
between, the six digits, all in the password box. An app that stays signed in won't ask again. If
an app saves your password and tries it later by itself, it will be refused until you type a new
code.

**Turn off** takes your password and a code. Lost both your authenticator and your recovery
codes? An administrator opens your account under **People** and chooses **Reset two-step
sign-in**. If you are the only administrator, run this where the server runs, then sign in with
your password:

```sh
docker compose exec shelfphonic shelfphonic reset-two-factor USERNAME
```

A reset signs the account out and removes its app passwords. Without two-step sign-in it also removes
passkeys and the link to a sign-in provider, so that nobody who had the account keeps a way in; add
them again afterwards. When you change your password yourself, untick the email address if it isn't
yours. Changing or resetting a password leaves two-step sign-in on.

A server can ask administrators for this (`SHELFPHONIC_REQUIRE_ADMIN_TWO_FACTOR=true`). Until you
turn it on, or sign in with a passkey, you can read but not manage anything; a banner says so.
If you add a passkey instead, sign out and back in with it.

## Passkeys

A passkey signs you in with your phone's or computer's screen lock, or a security key, without a
username or password. Under **Settings, Your account**, choose **Add a passkey**, name it, and type
your password (and a code, if you use two-step sign-in). Your device then asks you to confirm. The
sign-in page gets a **Sign in with a passkey** button. A passkey checks that it is you by itself,
so no code is asked.

You can rename and remove passkeys there. Removing one does not sign out devices that are already
signed in; use **Signed-in devices** for that. It does revoke your API keys. Lost a device? Remove its passkey, or ask an
administrator to choose **Remove passkeys** on your account under **People**.

Passkeys need the server to have a fixed https address, set as
[`SHELFPHONIC_PUBLIC_URL`](configuration/README.md), and work only when you open Shelfphonic at
that address. Whoever runs the server: if the host name changes, every passkey has to be added
again.

## Signing in with a provider

If you run an OpenID Connect provider, or trust one, people can sign in through it. Passwords
keep working.

**Setting it up** (administrators):

1. Set `SHELFPHONIC_PUBLIC_URL` to the address people use, such as `https://books.example.com`,
   and restart. A provider on your own network also needs its address in
   `SHELFPHONIC_OIDC_ALLOW`.
2. At the provider, create a client (application) for Shelfphonic. Enter the redirect URI shown
   under **Settings, Sign-in provider**: your address followed by `/api/v1/auth/oidc/callback`.
3. Under **Settings, Sign-in provider**, enter the issuer address, client ID and client secret,
   and a name for the button. Saving checks that the provider answers.

**Linking your account.** Under **Settings, Your account**, choose **Link account**, type your
password and sign in at the provider. From then on **Sign in with …** on the sign-in page opens
your account. Nothing is linked because a username or email address matches.

**New people.** By default only linked accounts can use the provider. With **Create accounts for
new people** on, anyone it signs in gets an ordinary account without a password, which sees no
libraries until you choose under **People** (or every library, if you tick that). To keep someone
out, turn their account off rather than deleting it, or remove them at the provider too.

**Two-step sign-in** is still asked for after the provider, on accounts that have it. **Roles and
permissions** are set under People only. Turning an account off blocks every way of signing in.
Turning it off only at the provider leaves sessions here open for up to 30 days.

**Accounts without a password** can't be used by Audiobookshelf apps. To set one, sign in and
within ten minutes use **Set password** under **Settings, Your account**, or ask an
administrator. Other changes that ask for a password need the same recent sign-in.

If the provider is unreachable or set up wrongly, people with a password sign in as usual. An
administrator can set a password for anyone without one. The server log says why an answer from
the provider was refused. Someone with access to the server can remove an account's passkeys and
provider link with:

```sh
docker compose exec shelfphonic shelfphonic reset-sign-in-methods USERNAME
```
