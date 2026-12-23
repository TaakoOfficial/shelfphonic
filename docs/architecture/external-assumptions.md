# External dependencies and unverified assumptions

Checked 2026-12-22.

| Dependency | Finding | Effect |
|---|---|---|
| Audiobookshelf API reference | Public, but self-described as unmaintained; omits the JWT flow | Needs captured client traffic before Phase 2 is called compatible |
| Audiobookshelf legacy tokens | Removal announced for no earlier than 2025-09-30; current state unverified | Open question 1 in the compatibility document |
| ShelfPlayer, Plappa, Prologue and others | Behaviour unverified | Each needs a device or simulator test |
| BookWarehouse | API documented; content sources not authorized | [ADR 0005](../decisions/0005-bookwarehouse.md) |
| BookOrbit | AGPL-3.0, PostgreSQL through Drizzle; no export path verified | Migration would read its database, pinned to a schema version |
| Audnexus, Hardcover, Google Books, Open Library | Terms and limits not yet reviewed | Review each before writing its adapter |
| Kobo sync, KOReader sync | Protocols not yet reviewed | Phase 4 |
| WHMCS | Module API not yet reviewed | Phase 5 |
| FFmpeg | Run as a separate program, never linked | Its licence does not extend to Shelfphonic; the container image must still carry its notices |
