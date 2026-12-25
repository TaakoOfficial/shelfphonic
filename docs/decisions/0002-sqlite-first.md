# 0002. SQLite first, PostgreSQL when it has full parity

**Since.** PostgreSQL was added with parity; see [ADR 0045](0045-postgresql.md). SQLite is still
the default.

**Decision.** Phase 1 supports SQLite only. No PostgreSQL option is present or
advertised.

**Why.** The specification forbids advertising PostgreSQL before parity is verified.
Search (FTS5 against `tsvector`), upserts, case-insensitive uniqueness and backup all
differ. SQLx's `Any` driver hides types without hiding those differences.

**Consequence.** SQL is confined to `db`, `auth`, `catalog`, `jobs` and `scanner`, never
in HTTP handlers. The PostgreSQL work is a second migration set, a second search
implementation, and the same integration suite run against both engines.
