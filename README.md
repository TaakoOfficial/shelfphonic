# Shelfphonic

**Your stories. Your server.**

Shelfphonic is a self-hosted home for your audiobooks and ebooks. Point it at your folders
and it builds a library you can browse, search and correct from any browser, without ever
changing your files.

It is one program with one data folder. There is no separate database, cache or cloud
account to run. Larger installations can keep the database in
[PostgreSQL](docs/installation/README.md#postgresql) instead.

> [!IMPORTANT]
> This is an early version (0.1.0). It organises a library, and plays audiobooks and opens ebooks
> in the browser. Support for Audiobookshelf apps is
> [experimental](docs/abs-compatibility/README.md): no phone app has been tested. See [what is missing](#what-is-missing).

![The home page, with books to carry on listening to and recently added ones](docs/images/home.png)

| Library | Book and player |
| --- | --- |
| ![A grid of book covers marked as audiobook, ebook or both](docs/images/library.png) | ![A book's page with the audio player and its list of chapters](docs/images/player.png) |

| Reader | On a phone |
| --- | --- |
| ![An ebook chapter open in the browser reader](docs/images/reader.png) | <img src="docs/images/phone.png" alt="The home page on a phone" width="260"> |

| The app: library | A book | Playing |
| --- | --- | --- |
| <img src="docs/images/mobile-library.png" alt="The mobile app's library, with books to carry on listening to" width="240"> | <img src="docs/images/mobile-book.png" alt="A book in the mobile app, with buttons to play and download it" width="240"> | <img src="docs/images/mobile-player.png" alt="The mobile app's player, with a sleep timer, chapters, queue and bookmarks" width="240"> |

<sub>Screenshots of the web app, and of the [mobile app](docs/user-guide.md#mobile-app) on an iPhone simulator, with a demonstration library. The books, people and covers in it are invented.</sub>

## What works

- An audiobook player with chapters, speed, a sleep timer and media keys. It remembers your place
  on every device, and saves what you heard without a connection once you are back online
- A [play queue](docs/user-guide.md#what-plays-next), the next book of a series by itself, and a
  few seconds repeated when you come back after a pause. Each can be left alone or switched off
- Audiobooks as single files or folders of tracks, with chapters, covers, series and
  narrators taken from tags, EPUB details or [folder names](docs/user-guide.md#organising-your-files)
- A [home page you arrange](docs/user-guide.md#the-home-page), with the next book of your series, new
  podcast episodes and books suggested from your own listening and reading, each saying why.
  Nothing is sent to an outside service
- A reader for EPUB, MOBI, AZW3, FB2, PDF, CBZ, CBR and CB7 books: contents, text size, light, sepia and dark pages, two-page
  and right-to-left comics, and your place on every device. Books can't run code or call out
- [Pages or continuous scrolling](docs/user-guide.md#how-the-page-looks) for books of running text, with line spacing,
  margins and font to choose, including fonts you upload
- [Highlights, notes and bookmarks](docs/user-guide.md#highlights-notes-and-bookmarks) that only
  you can see, exported as Markdown or JSON
- [Offline copies](docs/user-guide.md#without-a-connection) of books and podcast episodes in the
  browser, removed when you sign out. Tried in Chromium only.
- [Audiobook tools](docs/user-guide.md#audiobook-tools): edit chapters and track order, a report of gaps,
  damage and doubles, and new M4B files or tagged copies. Your own files are only read
- One entry per book, holding its audiobook and ebook editions together
- Search across titles, people, series, publishers and ISBNs that ignores accents and forgives
  misspellings
- Smart collections that fill themselves from rules you save
- Your own statistics: time listened, streaks, books finished, favourite authors and narrators,
  and [goals](docs/user-guide.md#goals) for books a year and listening a day
- Corrections that scans never undo, and that survive moving or renaming files
- [Looking up details](docs/user-guide.md#looking-up-details) and covers on Open Library, for one
  book or many, with your review before anything changes, off until you turn it on
- Accounts for the people you live with, each limited to the libraries you choose, and if you like
  to a [last day, a number of streams and an age rating](docs/user-guide.md#limits-on-an-account)
- Scans that can be paused or cancelled, carry on after a restart, and never empty your
  library because a network drive was offline
- Two-step sign-in with an authenticator app, for those who want it
- Passkeys, and signing in through your own OpenID Connect provider
- A [server page for administrators](docs/user-guide.md#activity): what is playing, bandwidth,
  processor, memory and disks, storage health and recent failures, all measured, none estimated
- Metrics for Prometheus, off unless you turn them on, with a Grafana dashboard
- [Free books](docs/user-guide.md#adding-free-books) from Project Gutenberg, Standard Ebooks and
  LibriVox, fetched into your library, each source off until you turn it on
- [Requests](docs/user-guide.md#asking-for-a-book): people ask for a book you don't have, and you answer
- [Podcasts](docs/user-guide.md#podcasts) from RSS feeds, played through your server or downloaded
  to it, with OPML import and export
- A private history of what you listened to and for how long
- Bookmarks you can name, shared with phone apps
- Playlists of your own and collections for everyone, played through in order
- [Moving from Audiobookshelf](docs/user-guide.md#moving-from-audiobookshelf): people, their place in
  each audiobook, bookmarks, history, collections and playlists, with a trial run first
- An [OPDS catalogue](docs/user-guide.md#reading-apps) so e-reader apps can browse, search and
  download ebooks, each with its own password. No reading app has been tested yet.
- [KOReader progress sync](docs/user-guide.md#koreader-progress-sync), so your place follows you
  between an e-reader and the web app. No device has been tested yet.
- A documented [HTTP API](docs/api/README.md), with [API keys](docs/user-guide.md#api-keys) for
  your scripts, limited to reading if you like
- Signed [webhooks](docs/user-guide.md#webhooks) when books arrive, requests are made or answered,
  or a backup fails
- [Plugins](docs/user-guide.md#plugins), run as separate services, for more sources of details and
  books, notifications, automations and import or export formats, with permissions you approve
- [Email](docs/user-guide.md#email), once an SMTP server is set up: send books to a Kindle or
  other e-reader, be told about answered requests and new episodes, and reset a forgotten password
- [Scheduled database backups](docs/installation/README.md#scheduled-backups) with integrity
  checks and configurable retention, and encrypted copies to a second drive or an S3 bucket
- Dark and light themes, phone to desktop, keyboard and screen reader support

## Quick start

You need [Docker](https://docs.docker.com/get-docker/). In a copy of this repository:

1. In `docker-compose.yml`, change `./books` to the folder that holds your books.
2. Run `docker compose up --detach --build`. The first build takes several minutes.
3. Open <http://localhost:8484> and create your account.
4. Add a library with the folder `/books`.

Before letting other computers reach it, read
[Installation](docs/installation/README.md#reaching-it-from-other-devices).

## Formats

| Format | Listed and downloadable | Details read from the file |
| --- | --- | --- |
| M4B, M4A, MP3, FLAC, AAC, OGG, Opus, WAV | Yes | Tags, chapters, length, cover |
| WMA | Yes; played converted to MP3 | Tags, chapters, length, cover |
| EPUB, KEPUB | Yes | Title, people, series, cover and more |
| FB2, also zipped (`.fb2.zip`, `.fbz`) | Yes | Title, people, series, cover and more |
| MOBI, AZW3 | Yes | Title, authors, cover and more |
| PDF | Yes | Title, authors, description and page count; no cover |
| CBZ, CBR, CB7 | Yes | Folder and file name, first page as cover, page count |
| TXT, HTML and others | No | |

## What is missing

- The [mobile app](docs/user-guide.md#mobile-app) has been run on an Android emulator and an
  iPhone simulator, not on a real phone, and is not in an app store. It has no CarPlay, and its
  Android Auto support has not been tried in a car.
- Tested support for Audiobookshelf apps. Podcasts, converted audio, smart collections and
  reading places are offered to them, but no real app has been tried with any of it.
- Exact EPUB position translation between an app and the browser. Apps can save a place,
  but the browser estimates it from the percentage read.
- Converting has only been tried in Chromium; Safari may refuse the web player's stream
- The queue and series autoplay haven't been tried on a locked phone, which may not start the next
  book until you look at it
- Tested support for OPDS reading apps
- Webhooks have only been tried against stand-in receivers, not real services. What is waiting to
  be sent is lost on a restart, and nothing is formatted for a particular chat service.
- Plugins can't add kinds of storage, and only the [example](examples/plugins/shelf-folder) has been
  tried against the server
- Kobo's built-in sync ([why](docs/decisions/0021-koreader-sync.md#kobo)), and KOReader sync tried on
  a real device
- Pages after the first in "solid" CBR comics of the older RAR 4 kind, pages in CB7 comics packed
  with anything but LZMA or LZMA2, and comics split over several files
- Searching the whole of Standard Ebooks, which is open to its supporters only. The sources of free
  books have only been tried against stand-ins, not the real services.
- Converting video podcast episodes a browser can't play
- Trying email with real mail services and e-readers; it has only been tried against stand-ins.
  Bounces are not seen, and there are no notifications to phones.
- MOBI and AZW3 books using Amazon's HUFF/CDIC compression can't be read in the browser
- Remote storage besides S3 and WebDAV. Folders your system has mounted do work.
- WebDAV has been tested with rclone 1.70.3. Nextcloud and NAS servers are still untested.
- Passkeys have only been tried with Chromium's virtual authenticator, and provider sign-in only
  against a test provider
- Looking up details from providers other than Open Library. Looking up many books at once has
  only been tried against stand-ins, not the real service.
- Age ratings from online sources or from FB2, MOBI and PDF files, and ratings for podcasts
- A sandbox for FFmpeg on Windows and macOS
  ([what they get](docs/decisions/0024-media-tool-launcher.md#what-is-not-covered))
- Tested offline copies in Safari, Firefox or on real phones, and downloads that carry on after the
  tab is closed

The [backlog](docs/development/backlog.md) says what comes next.

## Documentation

- [Installation](docs/installation/README.md): Docker, from source, PostgreSQL, HTTPS, backups, upgrades
- [Configuration](docs/configuration/README.md)
- [Hosting for others](hosting/README.md): one server per customer, limits and WHMCS
- [User and administrator guide](docs/user-guide.md)
- [Troubleshooting](docs/troubleshooting/README.md)
- [Performance](docs/performance/README.md): measurements, and how to repeat them
- [Architecture](docs/architecture/overview.md), [database](docs/architecture/database.md)
  and [decisions](docs/decisions)
- [Contributing](CONTRIBUTING.md) and [security](SECURITY.md)

## Licence

[AGPL-3.0-only](LICENSE). If you run a changed version for other people, you must offer them
its source.
