# Shelfphonic

**Your stories. Your server.**

Shelfphonic is a self-hosted home for your audiobooks and ebooks. Point it at your folders
and it builds a library you can browse, search and correct from any browser, without ever
changing your files.

It is one program with one data folder. There is no separate database, cache or cloud
account to run.

> [!IMPORTANT]
> This is an early version (0.1.0). It organises a library and plays audiobooks in the browser.
> **It cannot open ebooks yet**, only download them. Support for Audiobookshelf apps is
> [experimental](docs/abs-compatibility/README.md): no phone app has been tested. See [what is missing](#what-is-missing).

## What works

- An audiobook player with chapters, speed, a sleep timer and media keys. It remembers your place
  on every device, and saves what you heard without a connection once you are back online
- Audiobooks as single files or folders of tracks, with chapters, covers, series and
  narrators taken from tags, EPUB details or [folder names](docs/user-guide.md#organising-your-files)
- One entry per book, holding its audiobook and ebook editions together
- Search across titles, people, series, publishers and ISBNs that ignores accents
- Corrections that scans never undo, and that survive moving or renaming files
- Accounts for the people you live with, each limited to the libraries you choose
- Scans that can be paused or cancelled, carry on after a restart, and never empty your
  library because a network drive was offline
- A private history of what you listened to and for how long
- Bookmarks you can name, shared with phone apps
- Playlists of your own and collections for everyone, played through in order
- [Moving from Audiobookshelf](docs/user-guide.md#moving-from-audiobookshelf): people, their place in
  each audiobook, bookmarks, history, collections and playlists, with a trial run first
- A documented [HTTP API](docs/api/README.md)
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
| EPUB, KEPUB | Yes | Title, people, series, cover and more |
| PDF, MOBI, AZW3, FB2 | Yes | Folder and file name only |
| CBZ, CBR, TXT, HTML and others | No | |

## What is missing

- Reading ebooks in the browser
- Converting audio for phone apps. Only the web player gets a converted stream, when the browser
  can't play a file. Converting has only been tried in Chromium; Safari may refuse the stream.
- Tested support for Audiobookshelf apps
- Podcasts and comics
- S3, WebDAV and other remote storage. Folders your system has mounted do work.
- Looking up details online
- Watching folders for changes. Libraries are scanned on a schedule or when you ask.
- PostgreSQL. SQLite is the only database.
- Opening the web app or playing without a connection

The [backlog](docs/development/backlog.md) says what comes next.

## Documentation

- [Installation](docs/installation/README.md): Docker, from source, HTTPS, backups, upgrades
- [Configuration](docs/configuration/README.md)
- [User and administrator guide](docs/user-guide.md)
- [Troubleshooting](docs/troubleshooting/README.md)
- [Performance](docs/performance/README.md): measurements, and how to repeat them
- [Architecture](docs/architecture/overview.md), [database](docs/architecture/database.md)
  and [decisions](docs/decisions)
- [Contributing](CONTRIBUTING.md) and [security](SECURITY.md)

## Licence

[AGPL-3.0-only](LICENSE). If you run a changed version for other people, you must offer them
its source.
