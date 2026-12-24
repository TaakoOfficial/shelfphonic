# Performance

Measured December 2026 with the container image on one desktop computer: Docker Desktop on
Windows 11, 32 logical processors, 31 GB of memory available to Docker. Expect a small home
server to be slower. To repeat it: `python scripts/benchmark.py IMAGE`, which takes about ten
minutes.

The library was 100,000 one-line PDFs by 5,000 authors. They carry no tags, so scanning figures
cover walking folders and filling the database. **They say nothing about real audiobooks**, where
FFmpeg reads each file and takes most of the time. That has not been measured yet.

## Memory

Resident memory of the server process, without FFmpeg:

| When | Memory |
| --- | --- |
| Idle, 100,000 books, after a restart | 16 MB |
| After a scan that found nothing new | 150 MB |
| After about 500 further requests | 144 MB |

The goal is under 256 MB idle. An earlier build held 351 MB after its first scan. Smaller
database caches and the `MALLOC_` settings in the Dockerfile fixed that. Outside the container,
set the same variables on Linux to get the same result.

## Requests

One at a time, including Docker's network and reading the reply:

| Request | Median | 95th percentile | Slowest |
| --- | --- | --- | --- |
| Library, by title | 13 ms | 36 ms | 37 ms |
| Library, by author | 12 ms | 33 ms | 36 ms |
| Library, newest first | 12 ms | 33 ms | 35 ms |
| Last page by title | 21 ms | 41 ms | 42 ms |
| Search, one word | 28 ms | 47 ms | 55 ms |
| Search, two words | 12 ms | 34 ms | 35 ms |
| Search, first letters | 40 ms | 63 ms | 136 ms |
| All authors | 80 ms | 97 ms | 111 ms |

## Correcting spellings

A separate test: 100,000 books written straight into the database, with titles from 40,000 made-up
words, 5,000 authors and an ISBN each. Release build on the same computer under Windows, without a
container, requests made inside the process. Median of 15:

| Search | Median | Slowest |
| --- | --- | --- |
| One word, spelled right | 1 ms | 3 ms |
| Two words, spelled right, 3 matches | 2 ms | 3 ms |
| First four letters, 1,010 matches | 27 ms | 34 ms |
| One word misspelled | 215 ms | 246 ms |
| Two words misspelled | 176 ms | 256 ms |
| Nothing like it | 177 ms | 201 ms |

Only a search that finds fewer than five books reads the index's words, which is the 0.2 seconds.
Repeat it with
`cargo test --release -p shelfphonic-server --test integration -- --ignored search_at --nocapture`.

## API for Audiobookshelf apps

A different test: 100,000 audiobooks of ten files, half of them in 12,000 series, written straight
into the database. The server ran on Windows without a container. Median of eight requests:

| Request | Median |
| --- | --- |
| A page of 50 books | 120 to 140 ms |
| The same with series collapsed | 500 ms |
| The last page | 950 ms, collapsed 1,060 ms |
| Series or authors, one page | 490 to 540 ms |
| Home | 610 ms |
| Search | 820 ms |
| Library with all its filters | 840 ms, 1.5 MB |
| One book | 3 ms |

Lists count everything that matches on each request, which is what takes the time. A library
of a few thousand books needs a small part of it.

## Importing from Audiobookshelf

100,000 books on both sides, a tenth of them moved; 20 people, 40,000 positions and 300,000
listening sessions; a 321 MB database in a 24 MB backup. Windows, no container.

| | Time | Peak memory |
| --- | --- | --- |
| Upload and trial run | 19.6 s | 231 MB |
| Import | 20.4 s | 234 MB |

About 15 of those seconds are the listening history. Other changes on the server wait meanwhile, and
give up after 30 seconds. Import a much longer history when nobody is listening.

## Scanning

| | Time |
| --- | --- |
| First scan of 100,000 books | 492 s, about 200 a second |
| Scan with nothing changed | 2 to 7 s |

The first-scan time comes from the earlier build. Profiling a first scan showed that the cost is
handing about twenty small statements per book to SQLite's thread. Fewer statements would make it
faster.

## Scanning a bucket

Versity Gateway in Docker on the same Windows computer. Three audiobooks, 166.7 MB together: a
2 hour MP3, a 1 hour M4B with 30 chapters and a 10 minute FLAC. The first scan received 3.6 MB
from the bucket, in 12 requests. How long this takes over a real connection hasn't been measured.

## Not measured

Real media, several people at once, network drives, and small computers such as a Raspberry Pi.
