# Changelog

## Unreleased

First working version.

- Details can also be looked up in the German National Library and the Library of Congress, one
  book at a time or many. Each is off until an administrator turns it on.
- Where those give a recommended age, it is offered to administrators as a suggested age rating;
  nothing changes until one is accepted. MOBI and AZW3 books marked *Adult only* are rated 18 at
  their next scan.

- EPUB books that hold their own narration (EPUB 3 media overlays) can be read along with in the
  web reader: the sentence being read is highlighted and followed across pages and chapters.

- PDFs can now be highlighted, with notes, as books of running text can.

- Highlights, notes and bookmarks, in ebooks and audiobooks, can be made, changed and removed
  without a connection in books kept in the browser, and are sent later. Writing from two devices
  is kept from both.

- A **Notes** page lists your highlights and notes from all books, with search and filters.

- A daily reading goal, with progress and streaks, beside the other goals. Reading in the web
  reader is now timed, counting only the time between page turns, scrolls, taps and keys that are
  close together, so a book left open adds nothing.

- WOFF2 files are accepted as your own reader fonts.

- MOBI and AZW3 books using HUFF/CDIC compression can be read.

- PDF books with no cover get one from their first page, drawn by Poppler's `pdftoppm`, which the
  container image now holds. The next scan looks at existing PDFs without a cover again.

- Reordering an audiobook's tracks, or a scan that finds files added, removed or merged, now moves
  everyone's places, bookmarks and listening history with the audio they pointed at, apps included.
- **Even out the loudness** now measures the whole book first and then adjusts it (FFmpeg
  `loudnorm` in two passes).
- Podcast episodes the server has not downloaded can be converted as you listen, in the web player
  and in apps, if the publisher's server sends parts of files.

- Encrypted backup copies can also be sent to a WebDAV folder, set under **Settings, Backups**.
- Bounced mail is noticed, from a refusal while sending and, with the IMAP details of the sender's
  mailbox, from delivery reports. An address that doesn't exist gets nothing more until cleared.
- Each account can have its email in English, Spanish, French or German.
- In a Linux container, the server page shows the processor and memory limits.
- On Windows, FFmpeg and FFprobe are limited to 2 GiB of memory, and a file being put together is
  stopped when it passes its size limit.

- Files made by the audiobook tools can be deleted, from the book or under **Settings, Made
  files**, and `SHELFPHONIC_OUTPUT_MAX_BYTES` limits the space they take.

- A book recommended on the home page can be dismissed with **Not interested**, and brought back
  again. It applies to your account only.

- Mail, books on their way to e-readers and webhook deliveries are no longer lost when the server
  restarts. They wait in the database, with letters encrypted, and expire after a day at most.

- WMA files are now taken into libraries, with their tags, chapters and covers. No browser or phone
  plays WMA, so the server converts it as you listen, in the web player and in apps, and marks such
  files `needs_conversion` in the API.

- The mobile app now runs on an Android emulator and an iPhone simulator, which also takes its
  screenshots. That found downloaded audio not playing on iPhone, which is fixed. It has still not
  been run on a real phone; the entries below were written before it had run at all.
- The mobile app gained listening history and statistics (also for time heard offline), bookmarks,
  lists and a play queue with continuous listening, podcasts, conversion of formats the phone can't
  play, and reading of EPUB, PDF and comics with offline copies. None of it has been tried on a
  phone or emulator. The server has two new routes for converted audio,
  `/api/v1/files/{id}/hls/…` and `/api/v1/episodes/{id}/hls/…`, and names the app in listening
  history.
- Android Auto in the mobile app, off until turned on under Account: browse what you started,
  downloaded and your libraries, search, ask for a book by voice and pick a chapter. It has not been
  tried in a car or with the Desktop Head Unit. CarPlay is not included. The app also has
  Shelfphonic's own icon and launch screen.
- A mobile app for Android and iOS, in `mobile/`: sign in (with two-step codes), browse and search,
  play in the background with lock screen controls, chapters, speed and a sleep timer, keep your
  place in step, and download books. It has not yet been run on a phone or emulator, and there is
  no release build.
- Streaming nodes, optional: `shelfphonic node` on a second machine sends audio in place of the
  server, which still decides who may play what and still counts and cuts off what is sent.
  Addresses are signed and short-lived, nodes can be chosen by the listener's network, and may
  also run conversions. A server without `SHELFPHONIC_NODES` behaves as before.
- PostgreSQL, as an option for larger installations: set `SHELFPHONIC_DATABASE_URL`, or use
  `docker-compose.postgres.yml`. SQLite stays the default. An existing installation moves over, or
  back, with `backup` and `restore`, and backups work the same on both.
- Plugins: separate services, installed by address under Settings, that add sources of details and
  books, notifications, automations and import or export formats. An administrator approves what
  each may do; a private address must be listed in `SHELFPHONIC_PLUGIN_ALLOW`. Comes with an
  example plugin and an author guide.
- Plugins can hold a library's files, read in parts and never written; be chosen in **Look up many
  books**, where nothing they find is used until looked at; and ask for the podcast feeds to be
  read again or the database to be backed up, as well as for a scan. Events waiting for a plugin
  are kept through a restart.
- For people who host Shelfphonic for others: a management API, off unless
  `SHELFPHONIC_MANAGEMENT_TOKEN` is set, with limits on accounts, libraries, storage, monthly
  transfer, transfer rate and conversions; suspension; a name, logo, colour and support address;
  and health, version, use and backups. Tools under `hosting/` run one server per customer on
  Docker hosts, with domains, moves between hosts, a controller API and a WHMCS module that has
  not been tried inside WHMCS.
- A server page for administrators, under Activity: what is playing and how it is sent, bandwidth
  now and at its peak, processor, memory and disks, cache size and hit rate, storage health,
  background work, database health, stream errors and failed requests. Traffic and failures are
  kept for `SHELFPHONIC_HISTORY_DAYS` days.
- A Grafana dashboard for the Prometheus metrics, and a metric for bytes sent.
- Outgoing email over SMTP, set up by an administrator under Settings, with a test message. TLS is
  required unless the server is on a network listed in `SHELFPHONIC_SMTP_ALLOW`.
- Books can be sent by email to a Kindle or other e-reader, with a history of what the mail server
  accepted.
- People can confirm an email address and choose to be told when a book request is answered or a
  podcast has new episodes.
- A forgotten password can be reset with an emailed link, when email is set up and
  `SHELFPHONIC_PUBLIC_URL` is set. An administrator or `reset-password` setting a password removes
  the account's email address.
- Audiobook tools for people who may edit: change chapters and track order, kept through scans;
  a report of missing or overlapping chapters and duplicate or damaged files; combining tracks
  into one M4B, or copies with details, chapters and cover written in, with optional loudness
  evening. Originals are only read; new files go to `SHELFPHONIC_OUTPUT_DIR`.
- The home page can be arranged: sections move up and down or are hidden, kept with your account.
  New sections show the next book of your series, new podcast episodes, your favourite authors and
  narrators and your lists.
- Recommendations from your own listening and reading, each saying why, with no outside service.
- CB7 comics (7z archives) are added to libraries and can be read.
- The reader has line spacing, margin and font choices for EPUB, MOBI, AZW3 and FB2 books, and
  each person can upload up to ten fonts of their own (TrueType, OpenType or WOFF).
- Those books can be read as one continuous scroll instead of pages.
- Goals on the statistics page: books a year and minutes of listening a day, private to each
  person.
- An account can be given a last day, after which nothing it signed in with works.
- An account can be limited to a number of audiobooks and episodes playing at once. Downloads are
  not counted.
- Books have age ratings, read from EPUB and comic details and explicit audio tags, or set by hand.
  An account can be limited to an age, with unrated books shown only if you say so. Run a full scan
  to read the ratings of books you already have.
- The web player has a play queue for audiobooks and podcast episodes, kept on each device.
- When an audiobook ends, the next one of its series is announced and then played. This can be
  switched off.
- Resuming after a pause goes back a few seconds, more after a longer one, without losing your
  place. This can be switched off.
- API keys for scripts, under Settings: named, shown once, optionally read-only and expiring.
  A key never does more than its owner and can't touch accounts or sign-in. A new password or
  turning on two-step sign-in revokes them.
- Webhooks, for administrators: signed JSON to your own addresses when a scan adds books or ends,
  a book is asked for or answered, or a scheduled backup fails. Private addresses need
  `SHELFPHONIC_WEBHOOK_ALLOW`.
- Highlights in four colours, notes and bookmarks in the reader, private to each person and
  exportable as Markdown or JSON. PDFs and comics have page bookmarks with notes.
- Title, authors, description and page count are read from PDF files. Books already in a
  library take them at the next scan, unless you edited them. PDFs in a bucket or on a WebDAV
  server are downloaded once for this.
- FB2 books in a ZIP (`.fb2.zip`, `.fbz`) are added to libraries and can be read. Ones already
  in a library folder appear at the next scan.
- A book in several files can be downloaded as one ZIP.
- Podcast episodes that come only as video are listed and can be watched in the web app.
- Apps can play books in an S3 bucket or on a WebDAV server converted, as the web player can.
- The Requests button shows when your book request has been answered.
- A server can be set to ask administrators for two-step sign-in or a passkey before they can
  administer, with `SHELFPHONIC_REQUIRE_ADMIN_TWO_FACTOR=true`.
- CBR comics are added to libraries and can be read. Ones already in a library folder appear
  at the next scan.
- MOBI, AZW3 and FB2 books can be read in the web app.
- The reader names the part of a chapter you are in, not the last one in it.
- Scheduled backups can also be copied to a second folder or an S3 bucket, encrypted with age.
- Details and covers are read from FB2, MOBI and AZW3 books. Those already in a library get
  them at the next scan.
- An OPDS 2.0 (JSON) catalogue at `/opds/v2`, alongside the OPDS 1.2 one.
- Optional scheduled database backups with retention and Prometheus metrics. Manual,
  scheduled and pre-migration copies are verified before they get their final names.
- Audiobookshelf-compatible apps can save PDF and CBZ pages and EPUB reading positions.
  The web reader estimates EPUB positions from the fraction read.
- On Windows a canceled or timed-out media operation also stops FFmpeg when it was
  launched through a forwarding program such as Chocolatey's.
- The Docker image now includes CA certificates so the server can create its outbound
  HTTP client for remote libraries and other integrations.
- Audiobookshelf-compatible apps must send a valid access token for covers. Book covers
  follow library permissions even when the app has a cached image.
- FFmpeg and FFprobe are started with limits: no environment, their own empty folder, caps on
  memory and CPU time on Linux and macOS, and on Linux no other files, network or new processes
  where the kernel allows. `SHELFPHONIC_TOOL_SANDBOX=false` turns the Linux sandbox off
- Requests: anyone signed in can ask for a book the server doesn't have, and administrators
  decline it with a reason or mark it fulfilled, linking the book
- Free books from Project Gutenberg, Standard Ebooks (its newest releases) and LibriVox can be
  added to a library, once an administrator turns a source on and chooses a folder
- Apps made for Audiobookshelf are offered podcasts, converted audio for files they can't play,
  smart collections (read-only) and how far you have read. None of this has been tried with a
  real app.
- Passkeys: add, name and remove them, and sign in without a password
- Signing in with an OpenID Connect provider, linked by each person to their own account, with
  optional creation of new accounts
- Books and podcast episodes can be kept in the web app and played or read without a connection,
  with downloads that pause and resume. Places are sent when the connection returns
- Calibre libraries are read with their titles, series, tags, descriptions, identifiers and covers
- Details and covers can be looked up on Open Library from a book's edit screen, once an
  administrator turns it on
- Many books can be looked up at once, picked in the library or those lacking details, then
  reviewed one by one or several together. Matches that are certain can be used without asking,
  and only to fill empty details. Edits made by hand are never changed.
- Podcasts: subscribe to RSS feeds, play episodes through the server or download them to it, with
  show notes, places and history of your own, automatic downloads and retention, and OPML
- A page of your own statistics: time listened by day, week and month, streaks, books finished,
  and top authors and narrators
- Smart collections: saved rules whose books update by themselves
- Search finds books despite a misspelled title or name
- KOReader progress sync, with a password for each device; PDF and comic pages carry over to the
  web reader exactly, EPUB places approximately. No device has been tried yet. Kobo sync is left out.
- An administrator's reset of two-step sign-in now removes the person's app passwords too
- An OPDS catalogue for e-reader apps, with app passwords that can be revoked one at a time. No
  reading app has been tested yet.
- Two-step sign-in with an authenticator app, with recovery codes and ways to reset it
- Prometheus metrics at `/metrics`, off until a token is set
- EPUB, PDF and CBZ books can be read in the web app, and your place follows you between devices
- CBZ comics are added to libraries, with their first page as the cover
- A library's folders can be in an S3 bucket
- A library's folders can be on a WebDAV server
- A bucket or WebDAV server that keeps failing is left alone for a while, and nothing is marked
  missing because of it
- Backups from Audiobookshelf 2.3.0 can be imported; they were refused before
- The web app opens without a connection and says the server can't be reached
- Library folders are watched, and changes are scanned shortly after they happen
- The web player converts audio that the browser can't play
- Open apps are told of changes to playlists, collections and bookmarks
- Listening history, counting the web player as well as apps
- Bookmarks in the web player
- Collections and playlists, in the browser and in the app API
- Import of people, listening positions, bookmarks, history, collections and playlists from an Audiobookshelf backup
- Experimental: an API for Audiobookshelf apps. No phone app has been tested yet.
- A phone that loses the reply to a token refresh stays signed in
- Audiobook player with chapters, speed, sleep timer and media keys
- Listening progress shared between devices, and a Continue listening panel
- Audiobook and ebook libraries, scanned from local folders on demand or on a schedule
- Browsing, search, filters, series, authors, narrators and genres
- Editing details, combining and separating editions
- Accounts, permissions per library, device sessions and an audit log
- File downloads with byte ranges
- Backup, restore, integrity check and password reset commands
- Side navigation with library counts, and a home page of panels
- Container image, health checks and an OpenAPI document
