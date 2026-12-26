# Contributing

## Set up

You need a current stable Rust, Node.js 22 or newer with [pnpm](https://pnpm.io),
and FFmpeg on your `PATH`. On Linux the tests also need `pdftoppm` from Poppler; elsewhere they use
it if it is there.

```sh
cd web && pnpm install && pnpm build && cd ..
cargo run --package shelfphonic-server      # http://127.0.0.1:8484, data in ./data
```

For work on the web client, leave the server running and start `pnpm dev` in `web`. It
forwards API calls to port 8484.

## Check your change

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace       # also runs the example plugin, so needs node on the PATH

cd web
pnpm check && pnpm lint && pnpm test && pnpm build
cargo build --package shelfphonic-server && pnpm test:e2e
```

The server's tests run on SQLite. To run them on PostgreSQL too, as CI does, name a server with a
user that may create databases; each test makes and drops its own:

```sh
docker run --rm -d -p 127.0.0.1:5432:5432 -e POSTGRES_PASSWORD=test postgres:18-alpine -c max_connections=800
SHELFPHONIC_TEST_DATABASE_URL=postgres://postgres:test@127.0.0.1:5432/postgres cargo test --workspace
```

The browser tests need `pnpm exec playwright install chromium-headless-shell` once. They
start the real server with generated books, check accessibility in both themes, and leave a
picture of every page in `web/test-results`.

`python scripts/smoke_container.py IMAGE` checks a container image.
`python scripts/smoke_webdav.py IMAGE` runs it against a read-only rclone WebDAV server.
Run them one at a time because both use port 14285 on loopback.
`python scripts/benchmark.py IMAGE` measures performance.

The mobile app in `mobile/` has [its own checks](mobile/README.md). After changing the API it
uses, run `python scripts/mobile_live_test.py`, which needs Flutter.

## Where things go

[The overview](docs/architecture/overview.md) lists what each part owns. Some rules matter
more than they look:

- **Never write to a user's media.** The storage interface has no way to.
- **Every catalog query takes the caller's scope.** If you add an endpoint, add it to
  `other_libraries_are_invisible` in the integration tests.
- **After changing the API**, run `pnpm run api` in `web` and commit the result.
- **After a migration is released, never edit it.** Add another, in both `migrations` and
  `migrations-postgres`, with the same number.
- **Queries are written once**, in SQLite's form, through `db`. Where PostgreSQL needs different
  text, give both with `db::either`. Say where `NULL`s sort, and don't select a column that is
  neither grouped nor aggregated.
- **Performance claims need a measurement** that others can repeat.
- A decision that would surprise a newcomer gets a short record in `docs/decisions`.

Add a line to `CHANGELOG.md` for anything a user would notice.
