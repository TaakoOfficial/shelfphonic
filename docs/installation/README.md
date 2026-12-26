# Installation

## Docker

[The quick start](../../README.md#quick-start) covers a first run with the supplied
`docker-compose.yml`. What that file sets up:

- Your books are mounted read-only. Shelfphonic never writes to them.
- Everything it stores is in the `data` volume: the database, covers, keys and, for libraries in a bucket, cached files.
- The server runs as user 1000 with no special privileges on a read-only system.

**Permissions.** User 1000 must be able to read your books. If they belong to someone else,
add `user: "<uid>:<gid>"` to the service. If you also replace the `data` volume with a folder
of your own, that user must own the folder.

**Where to keep the data.** Use a local disk. SQLite is not safe on NFS or SMB shares. Your
books can be on a network share.

## PostgreSQL

The database is a file in the data folder unless you choose
[PostgreSQL](../configuration/README.md#postgresql). The data folder is still needed for covers,
keys, podcasts and backups.

### A new installation

Put these lines in the `.env` file beside `docker-compose.yml`, then run
`docker compose up --detach`. On Windows, separate the two files with `;` instead of `:`.

```dotenv
COMPOSE_FILE=docker-compose.yml:docker-compose.postgres.yml
POSTGRES_PASSWORD=<a long random value of letters and digits>
```

The password is set when the database is first made. Changing it later means changing it in
PostgreSQL too. Without Docker, or with a PostgreSQL server you already have, make an empty
database and set `SHELFPHONIC_DATABASE_URL` instead.

### Moving from SQLite

Accounts, books, places and everything else in the database move. Covers, keys and podcasts stay in
the data folder where they are.

1. With the server as it is now, take a backup. It must be the last thing that happens on it.

   ```sh
   docker compose exec shelfphonic shelfphonic backup /data/move.db
   docker compose stop
   ```

2. Add the two lines above to `.env`.
3. Load the backup into the new database, and start.

   ```sh
   docker compose run --rm shelfphonic restore /data/move.db
   docker compose up --detach
   ```

Sign in as before. The old `shelfphonic.db` is left in the data folder untouched, and `move.db`
can be deleted once you are content. If you start the server before restoring, it offers to create
a first account; restore anyway, after stopping it.

Moving back works the same way: back up, remove the two lines, `docker compose stop`, restore.
What changed on PostgreSQL is in that backup.

### Backups with PostgreSQL

Everything under [Backups](#backups) works as with SQLite: scheduled snapshots, encrypted copies,
`backup`, `restore` and `check`. A backup is a SQLite file holding everything, from one moment, so
it restores into either database. `restore` replaces what the database holds, in one transaction,
after writing it to the data folder as `shelfphonic.replaced-N.db`. The server must be stopped.

The rows pass through Shelfphonic, so a backup takes longer the more there is. For a large
installation you can also use `pg_dump` or PostgreSQL's physical backups.

For a new major version of PostgreSQL, take a backup, start the new version with an empty volume
and restore it, or follow PostgreSQL's own upgrade instructions.

## From source

You need Rust, Node.js 22 or newer with pnpm, and FFmpeg. For covers of PDF books that have none,
also [Poppler](https://poppler.freedesktop.org)'s `pdftoppm` (`poppler-utils` on Debian and
Ubuntu, `poppler` in Homebrew); everything else works without it.

```sh
cd web && pnpm install && pnpm build && cd ..
cargo build --release --package shelfphonic-server
SHELFPHONIC_DATA_DIR=/var/lib/shelfphonic ./target/release/shelfphonic
```

The program contains the web client, so you can copy that one file anywhere. It still
needs `ffmpeg` and `ffprobe` on the `PATH`.

## Reaching it from other devices

As supplied, only the computer running Shelfphonic can open it. Before you change that:

1. Put `SHELFPHONIC_SETUP_TOKEN=<a long random value>` in a file named `.env` beside
   `docker-compose.yml`, or create your account first.
2. Use HTTPS for anything beyond your own network. Without it, passwords can be read on the
   way. Shelfphonic leaves HTTPS to a reverse proxy. Without it, browsers also won't keep the
   app for opening without a connection, except on the computer running it.

Then remove `127.0.0.1:` from the port in `docker-compose.yml`, unless the proxy runs on the
same computer.

To use [passkeys](../user-guide.md#passkeys) or
[sign in with a provider](../user-guide.md#signing-in-with-a-provider), also set
`SHELFPHONIC_PUBLIC_URL` to the address people type, such as `https://books.example.com`.

### Tell Shelfphonic about the proxy

Set `SHELFPHONIC_TRUSTED_PROXIES` to the address the proxy connects from. Without it, everyone
appears to come from the proxy: one person's wrong passwords would lock out everybody, and
cookies would not be marked as HTTPS-only. Never include addresses that visitors could
connect from directly.

| The proxy runs | Value |
| --- | --- |
| On the same computer, Shelfphonic without Docker | `127.0.0.1` |
| On the same computer, Shelfphonic in Docker | Your Docker networks, usually `172.16.0.0/12` |
| In Docker beside Shelfphonic | Their shared network, usually `172.16.0.0/12` |

### Caddy

Gets and renews certificates by itself.

```caddyfile
books.example.com {
	reverse_proxy 127.0.0.1:8484
}
```

### Nginx

```nginx
server {
    listen 443 ssl;
    server_name books.example.com;
    ssl_certificate     /etc/ssl/books.example.com.pem;
    ssl_certificate_key /etc/ssl/books.example.com.key;

    location / {
        proxy_pass http://127.0.0.1:8484;
        proxy_http_version 1.1;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
        # Send large files straight through instead of storing them first.
        proxy_buffering off;
        # Room for an Audiobookshelf backup to import.
        client_max_body_size 4g;
    }
}
```

### Traefik

Not tested yet. With Traefik in the same Docker network, add to the service:

```yaml
labels:
  - traefik.enable=true
  - traefik.http.routers.shelfphonic.rule=Host(`books.example.com`)
  - traefik.http.routers.shelfphonic.entrypoints=websecure
  - traefik.http.routers.shelfphonic.tls.certresolver=letsencrypt
  - traefik.http.services.shelfphonic.loadbalancer.server.port=8484
```

`websecure` and `letsencrypt` are names from your own Traefik configuration.

### Cloudflare Tunnel

Not tested yet. Point the tunnel's public hostname at `http://127.0.0.1:8484` and trust the
address `cloudflared` connects from. All traffic, passwords included, is readable by
Cloudflare. Check that their current terms allow serving large media files.

## Backups

### Scheduled backups

To keep a week of daily database snapshots, put these lines in the `.env` file beside
`docker-compose.yml` and run `docker compose up --detach`.

```dotenv
SHELFPHONIC_BACKUP_INTERVAL_HOURS=24
SHELFPHONIC_BACKUP_KEEP=7
```

The schedule is off by default. It starts once the first account exists. On a new installation
allow a minute after setup. At startup Shelfphonic checks the most recent snapshot. If it
passes verification and is still current, the server waits out the rest of the interval.
Otherwise it takes a snapshot right away. Missed intervals produce just one new copy.

The `backups` directory inside the data folder is reserved for the scheduler. Names follow
`auto-<Unix milliseconds>-<UUID>.db`. Keep manual backups elsewhere. Only after a new copy
passes the database and foreign key checks does Shelfphonic remove older scheduled copies.
Allow space for one extra database while the next copy is being written. Setting the interval
back to zero leaves existing copies alone.

List the snapshots and copy one to another computer or disk. Replace `NAME.db` with a name
from the listing.

```sh
docker compose exec shelfphonic ls -1 /data/backups
docker compose cp shelfphonic:/data/backups/NAME.db .
```

The files contain private account data and reading history. Restrict access to them. A
snapshot on the same volume cannot protect against losing that disk. Keep a separate copy of
`secrets.key` as described below. Books, cover files and downloaded podcast episodes need
their own copies.

### Encrypted copies in a second folder

Each scheduled snapshot can also be copied, encrypted, to another folder: a mounted network
drive, a second disk, or a folder that a sync tool sends elsewhere. The encryption is
[age](https://age-encryption.org), so the copies open with the ordinary `age` tool.

1. On your own computer, not the server, make a key: `age-keygen -o shelfphonic-backups.key`.
   It prints the public key. **Keep the file safe and away from the server. Without it the copies
   cannot be opened, by anyone.**
2. Mount the folder into the container by uncommenting the line in `docker-compose.yml`. It must
   be writable by user 1000.
3. Add to `.env`, beside the interval above, with your public key:

   ```dotenv
   SHELFPHONIC_BACKUP_COPY_DIR=/backup-copies
   SHELFPHONIC_BACKUP_RECIPIENT=age1...
   ```

4. Run `docker compose up --detach`, then check that a file ending in `.db.age` appears in the
   folder. The public key from a current `age` is about 2,000 characters long; keep it on one line.

The server holds only the public key, so it can write copies and never read them. It does not
create the folder: if it isn't there, the copy fails, is reported like any backup failure and is
tried again every five minutes. A drive that is not mounted can leave an empty folder behind in its
place, which looks present, so watch the
[copy metric](../configuration/README.md#metrics) or look at the drive now and then. The same
number of copies is kept as of snapshots. Give each installation its own folder.

To restore, decrypt on your computer and then restore that file as below:

```sh
age -d -i shelfphonic-backups.key -o restored.db auto-....db.age
```

The copies hold the database only, so `secrets.key` and your media still need their own copies.
A decrypted file is not protected: delete it when you are done.

### Encrypted copies in an S3 bucket

The same encrypted copies can be sent straight to a bucket of Amazon S3 or a service that speaks
its protocol, with no drive to mount. It works alone or together with the folder.

1. Make the age key as in step 1 above.
2. Make a bucket, and a key for it that may **list, write and delete** objects there. Nothing
   needs to read them back.
3. Add to `.env`, beside the interval above:

   ```dotenv
   SHELFPHONIC_BACKUP_RECIPIENT=age1...
   SHELFPHONIC_BACKUP_S3_ENDPOINT=https://s3.eu-west-1.amazonaws.com
   SHELFPHONIC_BACKUP_S3_REGION=eu-west-1
   SHELFPHONIC_BACKUP_S3_BUCKET=my-backups
   SHELFPHONIC_BACKUP_S3_PREFIX=shelfphonic
   SHELFPHONIC_BACKUP_S3_ACCESS_KEY=...
   SHELFPHONIC_BACKUP_S3_SECRET_KEY=...
   ```

4. Run `docker compose up --detach`, then check that a file ending in `.db.age` appears in the
   bucket.

A server on your own network also needs `SHELFPHONIC_OUTBOUND_ALLOW`, as for
[a library in a bucket](../user-guide.md#files-in-an-s3-bucket). The keys are read from the environment and are not
stored in the database. A failed upload is counted and tried again every five minutes. A large
database is sent in 8 MiB pieces, and each has to arrive within a minute. Stopping the server in
the middle of one can leave unfinished pieces that the service charges for, so set a lifecycle
rule that removes incomplete multipart uploads.

The bucket keeps the same number of copies as there are snapshots. A key that may delete can also
delete every copy, if the server is taken over. To prevent that, give it no permission to delete,
set `SHELFPHONIC_BACKUP_S3_PRUNE=false`, and expire old copies with a lifecycle rule of the
bucket. A key that may write can still replace a copy, so turn on versioning or object lock too.

Get a copy back with the service's own tools, then decrypt and restore it as above.

### Encrypted copies in a WebDAV folder

The same copies can be sent to a folder on a WebDAV server, such as Nextcloud or a NAS. It works
alone or beside the folder and the bucket.

1. Make the age key as in step 1 above, and set the interval and
   `SHELFPHONIC_BACKUP_RECIPIENT` in `.env`. Restart the server.
2. Make a folder on the WebDAV server, and an app password if it offers one.
3. Under **Settings, Backups** (administrators), enter the folder's address, the user name and
   password, and save. The newest snapshot is sent right away. **Test the folder** writes a small
   file and removes it.

A server on your own network also needs `SHELFPHONIC_OUTBOUND_ALLOW`, and plain `http` only works
to an address listed there. Each copy is one request, so raise the upload limit of the server or a
proxy in front of it above the size of your database. A failed upload is tried again every five
minutes and shown on that page. The password is kept in the database, encrypted with
`secrets.key`, so after restoring on a new machine without that file, enter it again.

With **Remove old copies there** on, the folder keeps as many as this server keeps. A server that
is taken over can remove them all, so for protection against that use an account that keeps deleted
files or earlier versions.

This has been tried only against a stand-in, not against Nextcloud or any other real server.

### Manual backups and restore

```sh
docker compose exec shelfphonic shelfphonic backup /data/backup-2026-01-31.db
docker compose cp shelfphonic:/data/backup-2026-01-31.db .
```

This is safe while the server runs, and the copy is checked. It holds accounts, details,
corrections and history. It does not hold your books. Covers are not included either: after
restoring onto an empty data folder, use **Read every file again** on each library to bring
them back.

To restore a scheduled snapshot, use `/data/backups/NAME.db` in place of the manual backup
path below. Stop the server before restoring either kind.

```sh
docker compose stop
docker compose run --rm shelfphonic restore /data/backup-2026-01-31.db
docker compose up --detach
```

The database being replaced is kept beside the new one.

**Two-step sign-in and remote libraries.** The database holds the secrets shared with
authenticator apps, the keys to S3 buckets and the sign-ins to WebDAV servers, encrypted with
`secrets.key` in the data folder.
The backup does not include that file. Copy it once, and keep it apart from your backups:

```sh
docker compose cp shelfphonic:/data/secrets.key .
```

Restored without it, those libraries are still listed, and you enter their keys again with
**Change keys** or **Change sign-in**. Accounts with two-step sign-in can then sign in only with a recovery code;
reset it for them under **People**, or with `shelfphonic reset-two-factor USERNAME`, and they set
it up again. The `cache` folder never needs a backup.

Downloaded podcast episodes are in the `podcasts` folder of the data folder. The backup does not
include them. Without them, those episodes are played from the podcast's server again.

Codes depend on the time, so keep the server's clock set by the network. It may be up to half a
minute out.

## Monitoring

Set `SHELFPHONIC_METRICS_TOKEN` to a long random value; with the supplied Compose file, put
`SHELFPHONIC_METRICS_TOKEN=<value>` in `.env`. Then, in Prometheus:

```yaml
scrape_configs:
  - job_name: shelfphonic
    authorization:
      credentials_file: /etc/prometheus/shelfphonic-token
    static_configs:
      - targets: ['127.0.0.1:8484']
```

Over a network you don't trust, scrape through your HTTPS proxy (`scheme: https`). If nothing
outside needs the numbers, you can also block `/metrics` at the proxy. See
[what is measured](../configuration/README.md#metrics).

For graphs, import [grafana-dashboard.json](grafana-dashboard.json) in Grafana (**Dashboards, New,
Import**) and choose your Prometheus data source.

## Upgrades

```sh
git pull
docker compose up --detach --build
```

If the database needs to change, Shelfphonic saves a copy named `…before-migration-N.db` in the
data folder first, with either database. An older version refuses to open a newer database, so to
go back, restore that copy.
