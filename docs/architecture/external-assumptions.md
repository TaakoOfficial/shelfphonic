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
| Open Library [API](https://openlibrary.org/developers/api) | 1 request a second unnamed, 3 with a contact address; asks for caching; not for bulk copying | The only provider. 1 a second, ten-minute cache, a person behind every request |
| Open Library [covers](https://openlibrary.org/dev/docs/api/covers) | Not for crawling or bulk download; asks public sites to link to covers; 100 lookups by ISBN and the like per 5 minutes, not counting lookups by cover id | One cover by id at a time, fetched by the server |
| Open Library [licensing](https://openlibrary.org/developers/licensing) | The Internet Archive claims no new rights in the database; says rights may exist in some contributions, and names no licence | Details and covers are copied only when a person chooses them |
| Google Books [API](https://developers.google.com/books/docs/v1/using) and [API terms](https://developers.google.com/terms) | Needs a key or token; forbids building databases or permanent copies of content | Not used |
| [Audnexus](https://github.com/laxamentumtech/audnexus) | Collects from Audible; no title search; no terms for the data; points new projects elsewhere | Not used |
| Hardcover | Terms and limits not yet reviewed | Review before writing an adapter |
| Calibre library format | `Author/Title (id)/` with `metadata.opf` and `cover.jpg`, read from Calibre's source. Tried against generated libraries, not one Calibre made | [ADR 0015](../decisions/0015-metadata.md); try a real library |
| Kobo sync, KOReader sync | Protocols not yet reviewed | Phase 4 |
| WHMCS | Module API not yet reviewed | Phase 5 |
| FFmpeg | Run as a separate program, never linked | Its licence does not extend to Shelfphonic; the container image must still carry its notices |
