# External dependencies and unverified assumptions

Checked 2026-12-23.

| Dependency | Finding | Effect |
|---|---|---|
| Audiobookshelf API reference | Public, but self-described as unmaintained; omits the JWT flow | Checked against a recorded 3.0.1 server; each app still needs its own test |
| Audiobookshelf legacy tokens | 3.0.1 works without them, as do the clients read so far | Not issued here |
| Audiobookshelf backup format | Undocumented. Learned from backups of 3.0.1 | Other versions from 2.3 are assumed to share the columns read; [ADR 0008](../decisions/0008-import.md) |
| ShelfPlayer, Plappa, Prologue and others | Behaviour unverified | Each needs a device or simulator test |
| BookWarehouse | API documented; content sources not authorized | [ADR 0005](../decisions/0005-bookwarehouse.md) |
| BookOrbit | AGPL-3.0, PostgreSQL through Drizzle; no export path verified | Migration would read its database, pinned to a schema version |
| Audnexus, Hardcover, Google Books, Open Library | Terms and limits not yet reviewed | Review each before writing its adapter |
| Kobo sync, KOReader sync | Protocols not yet reviewed | Phase 4 |
| WHMCS | Module API not yet reviewed | Phase 5 |
| FFmpeg | Run as a separate program, never linked | Its licence does not extend to Shelfphonic; the container image must still carry its notices |
