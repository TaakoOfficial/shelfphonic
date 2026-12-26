# Configuration

Every option is an environment variable. Each also exists as a command-line option:
`SHELFPHONIC_DATA_DIR` is `--data-dir`. Everything else, such as libraries and people, is set in
the browser.

| Variable | Default | Purpose |
| --- | --- | --- |
| `SHELFPHONIC_DATA_DIR` | `data` (`/data` in the container) | Holds the database, covers, keys and cached files. An uploaded backup is kept in it while you import. |
| `SHELFPHONIC_DATABASE_URL` | none | A `postgres://` address, to keep the database [in PostgreSQL](#postgresql) instead of a file in the data folder. It holds a password and is never logged. |
| `SHELFPHONIC_BACKUP_INTERVAL_HOURS` | `0` | Hours between [verified database snapshots](../installation/README.md#scheduled-backups), 1 to 8760. Zero disables the schedule. |
| `SHELFPHONIC_BACKUP_KEEP` | `7` | Number of scheduled snapshots to keep, 1 to 365. Older copies are removed after the next successful backup. |
| `SHELFPHONIC_BACKUP_COPY_DIR` | none | An existing folder that gets an [encrypted copy](../installation/README.md#encrypted-copies-in-a-second-folder) of each scheduled snapshot. |
| `SHELFPHONIC_BACKUP_RECIPIENT` | none | The age public key the copies are encrypted to. Needed for a folder, a bucket, or a [WebDAV folder](../installation/README.md#encrypted-copies-in-a-webdav-folder), which is set in the web interface. |
| `SHELFPHONIC_BACKUP_S3_ENDPOINT` | none | The S3 server that gets an [encrypted copy](../installation/README.md#encrypted-copies-in-an-s3-bucket) of each scheduled snapshot. Set with the bucket and both keys. |
| `SHELFPHONIC_BACKUP_S3_BUCKET` | none | The bucket. |
| `SHELFPHONIC_BACKUP_S3_PREFIX` | none | A folder in the bucket. |
| `SHELFPHONIC_BACKUP_S3_REGION` | `us-east-1` | The region the bucket is in. |
| `SHELFPHONIC_BACKUP_S3_ACCESS_KEY` | none | The key's ID. |
| `SHELFPHONIC_BACKUP_S3_SECRET_KEY` | none | The key's secret. |
| `SHELFPHONIC_BACKUP_S3_PRUNE` | `true` | Whether old copies are removed from the bucket. `false` leaves that to the bucket's own rules. |
| `SHELFPHONIC_OUTPUT_DIR` | `output` in the data folder | Where the [audiobook tools](#output-folder) write new files |
| `SHELFPHONIC_LISTEN` | `127.0.0.1:8484` (`0.0.0.0:8484` in the container) | Address and port |
| `SHELFPHONIC_TRUSTED_PROXIES` | none | Addresses or networks, separated by commas, whose `X-Forwarded-For` and `X-Forwarded-Proto` are believed. See [Installation](../installation/README.md#tell-shelfphonic-about-the-proxy). |
| `SHELFPHONIC_MEDIA_ROOTS` | none | Folders, separated by commas. When set, libraries must be inside one of them. |
| `SHELFPHONIC_SETUP_TOKEN` | none | When set, creating the first account requires this value |
| `SHELFPHONIC_METRICS_TOKEN` | none | At least 16 characters. When set, [`/metrics`](#metrics) answers requests that carry it. |
| `SHELFPHONIC_MANAGEMENT_TOKEN` | none | At least 32 characters. Only for a [server someone else manages](../user-guide.md#hosted-servers): turns on the [management API](../api/README.md#management-api-managementv1) under `/management`. |
| `SHELFPHONIC_HISTORY_DAYS` | 7 | Days that the [server page](../user-guide.md#activity) keeps its record of traffic and failed requests in the database, at most 90. 0 keeps it in memory only and removes what was there. |
| `SHELFPHONIC_REQUIRE_ADMIN_TWO_FACTOR` | `false` | `true` keeps administrators from [administering](../user-guide.md#two-step-sign-in) until they have two-step sign-in, or signed in with a passkey |
| `SHELFPHONIC_APP_API` | `true` | `false` turns off the [API for Audiobookshelf apps](../abs-compatibility/README.md) |
| `SHELFPHONIC_OUTBOUND_ALLOW` | none | Addresses or networks, separated by commas, on your own network that an S3 or WebDAV server may be at, such as `192.168.1.10`. Public addresses need no entry. Link-local and cloud metadata addresses are always refused. |
| `SHELFPHONIC_PUBLIC_URL` | none | The address people use, such as `https://books.example.com`, with no path. Needed for [passkeys](../user-guide.md#passkeys), which also require https (or `localhost`) and a host name rather than an IP address, for [signing in with a provider](../user-guide.md#signing-in-with-a-provider), and for [resetting passwords by email](../user-guide.md#forgotten-passwords). |
| `SHELFPHONIC_OIDC_ALLOW` | none | Addresses or networks, separated by commas, on your own network that the OpenID Connect provider may be at. Public providers need no entry and must use https; plain http is only ever sent to a listed address. |
| `SHELFPHONIC_WEBHOOK_ALLOW` | none | The same, for [webhooks](../user-guide.md#webhooks). Public receivers need no entry and must use https; plain http is only ever sent to a listed address. |
| `SHELFPHONIC_PLUGIN_ALLOW` | none | The same, for [plugins](../user-guide.md#plugins). Public plugins need no entry and must use https; plain http is only ever sent to a listed address. |
| `SHELFPHONIC_SMTP_ALLOW` | none | Addresses or networks, separated by commas, on your own network that the [mail server](../user-guide.md#email) may be at. Public servers need no entry. Sending without TLS only reaches listed addresses. |
| `SHELFPHONIC_DNB_URL`, `SHELFPHONIC_LOC_URL` | `https://services.dnb.de/sru/dnb`, `https://lx2.loc.gov/sru/lcdb` | The library catalogues' search services. Only needed for testing against a stand-in. Nothing is asked until an administrator turns a source on. |
| `SHELFPHONIC_OPENLIBRARY_URL`, `SHELFPHONIC_OPENLIBRARY_COVERS_URL` | `https://openlibrary.org`, `https://covers.openlibrary.org` | Where [looked-up details](../user-guide.md#looking-up-details) come from. Only needed for testing against a stand-in. Nothing is asked until an administrator turns it on. |
| `SHELFPHONIC_GUTENBERG_MIRROR_URL` | `https://gutenberg.pglaf.org` | The Project Gutenberg mirror that [added books](../user-guide.md#adding-free-books) come from. Use a mirror, not the main site, which forbids automated use. |
| `SHELFPHONIC_STANDARD_EBOOKS_URL`, `SHELFPHONIC_LIBRIVOX_URL` | `https://standardebooks.org`, `https://librivox.org` | The other sources of free books. Only needed for testing against a stand-in. Nothing is asked of a source until an administrator turns it on. |
| `SHELFPHONIC_CONTENT_MAX_BOOK_MB` | `4096` | The largest book, all its files together, that is added from a source |
| `SHELFPHONIC_PODCAST_ALLOW` | none | The same, for podcast feeds and their audio and artwork. Needed only for a feed on your own network. |
| `SHELFPHONIC_PODCAST_MAX_MB` | `10240` | Space for downloaded podcast episodes in all, in the data folder |
| `SHELFPHONIC_PODCAST_MAX_EPISODE_MB` | `500` | The largest episode that is downloaded or played |
| `SHELFPHONIC_PODCAST_REFRESH_MINUTES` | `60` | Minutes between readings of each feed, 5 to 10080. `0` turns scheduled reading off; newly imported feeds are still read once. |
| `SHELFPHONIC_CACHE_MB` | `10240` | Space for local copies of files that are in a bucket, kept in the data folder. It can be exceeded by the files fetched in the last minute. A larger single file can't be converted. |
| `SHELFPHONIC_SCAN_WORKERS` | `2` | Books read at once during a scan, 1 to 32. Raise it for fast disks. |
| `SHELFPHONIC_WATCH_DELAY` | `30` | Seconds a library folder must be quiet after a change before it is scanned, up to 3600. A folder that never goes quiet is scanned after ten times this. `0` turns watching off. |
| `SHELFPHONIC_MAX_TRANSCODES` | `4` | Audio files converted at once for browsers that can't play them, up to 64. Each uses about one FFmpeg process. `0` turns converting off. |
| `SHELFPHONIC_FFPROBE`, `SHELFPHONIC_FFMPEG` | `ffprobe`, `ffmpeg` | Where to find FFmpeg |
| `SHELFPHONIC_PDFTOPPM` | `pdftoppm` | Where to find Poppler's `pdftoppm`, which draws the cover of a PDF book that has none. Without it such books have no cover, and the log says so at start. See [ADR 0026](../decisions/0026-ebook-details.md#pdf-covers). |
| `SHELFPHONIC_TOOL_SANDBOX` | `true` | On Linux, shuts FFmpeg, FFprobe and pdftoppm off from other files, the network and new processes, as far as the kernel allows; the log says at start how far that is. Limits on time and memory stay when this is `false`. See [ADR 0024](../decisions/0024-media-tool-launcher.md). |
| `SHELFPHONIC_LOG` | `info` | Level, or a filter such as `info,shelfphonic_server=debug` |
| `SHELFPHONIC_LOG_FORMAT` | `text` | `text` or `json` |

`docker-compose.yml` also reads `SHELFPHONIC_PORT`, the port on your computer. The default is 8484.
With `docker-compose.postgres.yml` it reads `POSTGRES_PASSWORD`, which makes the address above.

## PostgreSQL

SQLite is the default and needs no setting up. PostgreSQL is for larger installations that want
the database on a database server, with its monitoring, replication and backups. Every feature
works on both. [Installation](../installation/README.md#postgresql) covers setting it up and moving
an existing installation.

- PostgreSQL 16 or later, built with ICU, as the official images are.
- A database for Shelfphonic alone, in UTF-8, with a user that owns it. No superuser or extension
  is needed.
- `postgres://user:password@host:5432/database`. Characters such as `@`, `/`, `#` or `%` in a
  password are written as `%40`, `%2F`, `%23` and `%25`.
- To require TLS to a database across a network, add `?sslmode=verify-full`; `sslrootcert=` names a
  private certificate authority. Without `sslmode`, TLS is used if the server offers it and its
  certificate is not checked.
- One server for each database. A second one on the same database is not supported.

What differs from SQLite:

- Books that match a search equally well, or nearly, may come in a different order.
- Usernames, library names and sorting ignore the case of every letter, not only A to Z: `Émile`
  and `émile` are one username.
- The character NUL, which PostgreSQL can't store, is kept as `\u{FFFD}`.
- Changes are written one after another, as with SQLite, so it does not make writing faster.

## Output folder

The [audiobook tools](../user-guide.md#audiobook-tools) write every new file below this folder, as
`Author/Title [id]`, and replace nothing. A folder you set must already exist and be writable by
the server; the default is made at start. The server removes what it made there only when somebody
asks it to, under the book's audiobook tools or **Settings, Made files**. A new file needs about as
much space as the book, and a little more while it is made.

`SHELFPHONIC_OUTPUT_MAX_BYTES` (default `0`, no limit) is the most that made files may take in all,
in bytes: for 50 GB, `50000000000`. A job that would not fit is refused, going by the size expected
of it, and what was actually made is checked again before it is kept. Files still being made are not
counted. A hosting limit on stored bytes, where one is set, applies as well.

In Docker, mount a folder and name it, for example `./made:/output` under `volumes` and
`SHELFPHONIC_OUTPUT_DIR=/output`. Keep it outside your library folders unless you want the next
scan to add the new files as books.

## Commands

| Command | Purpose |
| --- | --- |
| `shelfphonic` | Run the server |
| `shelfphonic backup FILE` | Copy the database, to a SQLite file whichever database is used. Safe while the server runs. |
| `shelfphonic restore FILE` | Replace the database. Stop the server first. |
| `shelfphonic check [FILE]` | Look for damage |
| `shelfphonic reset-password USERNAME` | Set a new password, typed or piped in |
| `shelfphonic reset-two-factor USERNAME` | Turn off two-step sign-in for an account and sign it out |
| `shelfphonic reset-sign-in-methods USERNAME` | Remove an account's passkeys and provider link, and sign it out |
| `shelfphonic openapi` | Print the API description |
| `shelfphonic healthcheck` | Fail unless the server is ready |

## Streaming nodes

Optional; see [streaming nodes](../user-guide.md#streaming-nodes) for what they do.

The server has two settings. Without the first, nothing about nodes is turned on.

| Variable | Default | Meaning |
| --- | --- | --- |
| `SHELFPHONIC_NODES` | none | A JSON file that lists the nodes. Read at start. |
| `SHELFPHONIC_NODE_URL_SECONDS` | `600` | How long an address on a node can be used to begin a request, 5 to 86400 |

The file is a list like this. Keep it readable by the server only, since it holds the tokens.

```json
[
  {
    "name": "berlin",
    "url": "https://berlin.books.example.com",
    "token": "a long random value of its own, 32 characters or more",
    "networks": ["203.0.113.0/24"]
  }
]
```

`name` is up to 40 small letters, digits and hyphens. `url` is where listeners reach the node,
and needs a host name other than the server's. `networks` is optional: a listener inside one of
them gets the nodes that list it, anyone else gets the nodes that list none.

A node is started with `shelfphonic node`. It reads these, and also
`SHELFPHONIC_LISTEN`, `SHELFPHONIC_DATA_DIR` and `SHELFPHONIC_LOG`. It has no database.

| Variable | Default | Meaning |
| --- | --- | --- |
| `SHELFPHONIC_PRIMARY_URL` | required | The server. `https`, unless it is on this machine or a private network. |
| `SHELFPHONIC_NODE_TOKEN` | required | This node's token, as in the file |
| `SHELFPHONIC_NODE_MEDIA` | required | The media folders, separated by commas. `folder on the server=folder here` where they differ. |
| `SHELFPHONIC_NODE_TRANSCODES` | `0` | Audio conversions at once. 0 sends files only. |

A node speaks plain HTTP. For listeners outside your network put a TLS proxy in front of it,
as for the server, and don't let the proxy cache or log `/media/` addresses.

## Metrics

`/metrics` gives numbers in the Prometheus format. It is off, and answers 404, until
`SHELFPHONIC_METRICS_TOKEN` is set. Then it wants `Authorization: Bearer <that value>`; signing in
to Shelfphonic does not open it.

| Metric | Meaning |
| --- | --- |
| `shelfphonic_http_requests_total` | Requests answered, by method and class of status |
| `shelfphonic_http_request_duration_seconds` | Histogram of the time until an answer started; sending a file is not included |
| `shelfphonic_http_response_bytes_total` | Bytes of response bodies sent, without headers |
| `shelfphonic_sign_ins_total` | Sign-ins that succeeded and that were refused |
| `shelfphonic_accounts`, `_sessions`, `_libraries`, `_books` | How much there is |
| `shelfphonic_storage_offline` | Library folders that can't be reached |
| `shelfphonic_scans` | Scans queued, running and paused |
| `shelfphonic_conversions`, `_conversions_limit` | Audio conversions now, and allowed |
| `shelfphonic_database_bytes` | Size of the database file |
| `shelfphonic_node_up`, `_node_transfers`, `_node_sent_bytes_total` | Per streaming node, when there are any |
| `shelfphonic_backup_interval_seconds` | Configured backup interval, zero when disabled |
| `shelfphonic_backup_last_success_timestamp_seconds` | Unix time when the latest verified scheduled snapshot began, zero until one is known |
| `shelfphonic_backup_copy_last_success_timestamp_seconds` | Unix time of the snapshot in the latest encrypted copy, zero until one is known |
| `shelfphonic_backup_upload_last_success_timestamp_seconds` | The same for the latest copy in the backup bucket |
| `shelfphonic_backup_webdav_last_success_timestamp_seconds` | The same for the latest copy in the WebDAV folder |
| `shelfphonic_backup_failures_total` | Scheduled backup and retention failures since startup |
| `shelfphonic_start_time_seconds`, `shelfphonic_build_info` | When it started, and which version |

Counters start again from zero with the server. No metric or label names a person, a book, a
path or an address. [Installation](../installation/README.md#monitoring) shows how to scrape it.

## Health and logs

`/health/live` answers while the program runs. `/health/ready` answers 200 only when the
database does too. Logs go to standard error. They never contain passwords, tokens or query
strings.
