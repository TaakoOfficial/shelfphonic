# Contributing

## Set up

You need a current stable Rust, Node.js 22 or newer with [pnpm](https://pnpm.io),
and FFmpeg on your `PATH`.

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

The browser tests need `pnpm exec playwright install chromium-headless-shell` once. They
start the real server with generated books, check accessibility in both themes, and leave a
picture of every page in `web/test-results`.

`python scripts/smoke_container.py IMAGE` checks a container image.
`python scripts/smoke_webdav.py IMAGE` runs it against a read-only rclone WebDAV server.
Run them one at a time because both use port 14285 on loopback.
`python scripts/benchmark.py IMAGE` measures performance.

## Where things go

[The overview](docs/architecture/overview.md) lists what each part owns. Some rules matter
more than they look:

- **Never write to a user's media.** The storage interface has no way to.
- **Every catalog query takes the caller's scope.** If you add an endpoint, add it to
  `other_libraries_are_invisible` in the integration tests.
- **After changing the API**, run `pnpm run api` in `web` and commit the result.
- **After a migration is released, never edit it.** Add another.
- **Performance claims need a measurement** that others can repeat.
- A decision that would surprise a newcomer gets a short record in `docs/decisions`.

Add a line to `CHANGELOG.md` for anything a user would notice.
