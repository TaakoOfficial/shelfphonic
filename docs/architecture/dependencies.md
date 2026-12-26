# Dependencies and licences

Reviewed December 2026. This is an engineering check, not legal advice.

Shelfphonic's code is **AGPL-3.0-only**. CI runs `cargo deny`, which rejects any Rust
package whose licence is not on the list in `deny.toml`, has a known vulnerability, was yanked, or
comes from somewhere other than crates.io. `pnpm audit` checks the web packages.

## In the server

Every Rust package is under one of MIT, Apache-2.0, BSD-2-Clause, BSD-3-Clause, Zlib, Unicode-3.0, ISC,
BSL-1.0, CC0-1.0 or CDLA-Permissive-2.0 (the last covers a list of certificates), or offers one of
those as a choice, except the WebAuthn packages, which are under MPL-2.0 and named one by one in
`deny.toml`. All can be part of an AGPL-3.0 program. The direct ones:

| Purpose | Packages | Licence |
| --- | --- | --- |
| Web server | axum, tower-http, tokio, tokio-util, futures, bytes, mime_guess | MIT or MIT/Apache-2.0 |
| Database | sqlx, which includes SQLite (public domain) | MIT/Apache-2.0 |
| Security | argon2, bcrypt (only for imported passwords), jsonwebtoken, getrandom, subtle, blake3, md-5 (KOReader only), ipnet, aws-lc-rs (stored keys) | MIT/Apache-2.0, BSD-3-Clause, CC0/Apache-2.0, ISC |
| Media | quick-xml, zip, image, unicode-normalization | MIT or MIT/Apache-2.0, Unicode-3.0 |
| CBR comics | rar-reader, pinned to 0.1.0 | BSD-2-Clause |
| Ebook details | encoding_rs, base64 | MIT/Apache-2.0, BSD-3-Clause |
| Checking WOFF2 fonts | brotli-decompressor, without its `unsafe` features (with alloc-no-stdlib, alloc-stdlib) | BSD-3-Clause/MIT, BSD-3-Clause |
| Reading Project Gutenberg's catalogue | csv (with csv-core) | MIT/Unlicense |
| Processor, memory and disk readings for the server page | sysinfo, `system` and `disk` only (with windows-sys or libc underneath), and http-body to count what is sent | MIT, MIT/Apache-2.0 |
| Passkeys | webauthn-rs, webauthn-rs-proto (with webauthn-rs-core, webauthn-attestation-ca and crypto-glue) | MPL-2.0 |
| OpenID Connect | openidconnect (with oauth2), url, http | MIT, MIT/Apache-2.0 |
| QR code for two-step sign-in | qrcode, without its image features | MIT/Apache-2.0 |
| API description | utoipa, utoipa-axum | MIT/Apache-2.0 |
| Limiting FFmpeg and FFprobe (Unix) | rustix; on Linux landlock, seccompiler, libc | MIT/Apache-2.0, Apache-2.0/BSD-3-Clause |
| Stopping media tools and their child processes, and limiting their memory (Windows) | processkit, pinned to 3.3.4, `limits` feature | MIT |
| Encrypted backup copies | age (with age-core) | MIT/Apache-2.0 |
| Outgoing email | lettre | MIT |
| Reading bounce reports | async-imap (with imap-proto), mail-parser 0.11 (1.x needs a newer Rust), tokio-rustls, rustls-platform-verifier | MIT/Apache-2.0, Apache-2.0 |
| Watching folders | notify, same-file | CC0-1.0, MIT/Unlicense |
| Remote storage | object_store, reqwest, with aws-lc for TLS and signing | MIT/Apache-2.0, ISC |
| WebDAV listings | quick-xml, percent-encoding, httpdate | MIT, MIT/Apache-2.0 |
| Everything else | clap, serde, serde_json, tracing, tracing-subscriber, thiserror, anyhow, uuid, async-trait, rust-embed, dunce, tempfile | MIT or MIT/Apache-2.0 |

`deny.toml` ignores one advisory, RUSTSEC-2023-0071: a timing weakness in private-key
operations of the `rsa` crate, which openidconnect uses only to verify with public keys.

## In the web client

| Purpose | Packages | Licence |
| --- | --- | --- |
| Framework | Svelte, SvelteKit | MIT |
| Styling | Tailwind CSS | MIT |
| API client | openapi-fetch | MIT |
| PDF reader | pdf.js (pdfjs-dist), with its JavaScript JBIG2 and JPEG 2000 decoders | Apache-2.0, BSD |
| Icons | Lucide | ISC |
| Fonts | Literata, Instrument Sans | OFL-1.1, may be bundled |

The tests also use the `brotli` crate, to make WOFF2 files (MIT/BSD-3-Clause); it is not
distributed.

Vite, TypeScript, ESLint, Prettier, Vitest, Playwright and axe-core (MPL-2.0) are used only
while developing and are not distributed.

## Beside the server

**FFmpeg** runs as a separate program and is not linked in. The container image installs
Debian's package, which is under the GPL. Whoever publishes images must keep Debian's licence
files in them, as the Dockerfile does, and be able to point to the matching source.

**Poppler's `pdftoppm`** also runs as a separate program, to draw the cover of a PDF book. The
image installs Debian's `poppler-utils` (GPL) and `poppler-data` (GPL and Adobe's terms for its
character maps), on the same terms as FFmpeg.

The base image is Debian. Its packages keep their own licences.

## To do before the first public release

- Ship the notices that MIT, BSD, ISC and OFL ask for, collected from the locked versions.
