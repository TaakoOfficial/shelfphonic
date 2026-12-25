# 0045. Optional PostgreSQL

## Context

Larger installations want the database on a database server: their own backups, monitoring and
replication, and storage that is not a file beside the server. SQLite stays the default and must not
change for anyone who does not ask for PostgreSQL. The server holds about 560 queries, written for
SQLite, and several things that only SQLite has:

| What | Where |
| --- | --- |
| FTS5 index, `fts5vocab`, `bm25`, a delete trigger | search |
| `STRICT` and `WITHOUT ROWID` tables, `INTEGER PRIMARY KEY` rowids | schema |
| `COLLATE NOCASE`, binary comparison elsewhere, case-blind `LIKE` | schema and queries |
| `json_each`, `json_group_array`, `instr`, `unixepoch`, `printf`, `GLOB`, `OR IGNORE` | queries |
| `PRAGMA`s, `VACUUM INTO`, `integrity_check`, file copies | open, backup, restore |
| Exactly one writing connection | every limit and check-then-write |

## Decision

### One set of queries

A small layer in `db` stands where SQLx stood: `query`, `query_as`, `query_scalar`, a builder, a
pool and a transaction that each hold one of the two drivers. Queries stay written once, in SQLite's
form. For PostgreSQL the layer numbers the `?` placeholders and turns `LIKE` into `ILIKE`. The
PostgreSQL schema supplies what else it can by the same name: a collation called `nocase` and the
functions `instr`, `json_each`, `json_group_array`, two-argument `max` and `min`, and `unixepoch`.
Where the two really differ, a query carries both texts side by side. That is the full-text search
and a few aggregates.

Rejected:

- **SQLx's `Any` driver.** It rewrites nothing, so the dialect work would remain, and it carries
  fewer types than either driver.
- **A second copy of the queries**, or a repository trait with two implementations. Two copies of
  560 queries drift, and the access checks are inside them.
- **A compile-time feature** that picks one driver. It needs two builds and two images, and moving an
  installation would need both.
- **An ORM or query builder library.** It would mean rewriting every query and reviewing every
  access rule again.

The layer encodes each bound value for both drivers, so a type that one of them cannot take does not
compile.

### The schema

`migrations-postgres` begins with one file that is the SQLite schema at version 38. From there on,
a change is a pair of migrations with the same number, and a test compares the tables and columns of
the two. Whole numbers are `BIGINT`, `REAL` is `DOUBLE PRECISION`, `BLOB` is `BYTEA`, and columns
that hold yes or no are `BOOLEAN` (queries write `TRUE`, `FALSE` and `NOT`, which SQLite reads the
same way). Text is compared byte for byte (`COLLATE "C"`), as in SQLite, so under it `lower` and
`ILIKE` fold ASCII only, as SQLite's do. Because PostgreSQL sorts nulls last and SQLite first,
`ORDER BY` on a column that can be null says which.

Columns that were `NOCASE` use an ICU collation that ignores case. It ignores it for all letters,
not only ASCII: on PostgreSQL `Émile` and `émile` are one username.

### One writer, still

Much code checks and then writes: account and library limits, request and download limits, "the
first account", one-use codes, token rotation, the last administrator. All of it is correct because
SQLite lets one writer in at a time. PostgreSQL does not, and making each case safe by itself (row
locks, constraints, `SERIALIZABLE` with retries) would be a long list that the next feature could
silently fail to join.

So on PostgreSQL every write transaction, and every single statement that writes, first takes one
advisory lock (`pg_advisory_xact_lock`) held until it commits. Writers run one after another across
all processes that use the database, including the command line tools, which keeps the guarantee
all of that code was written against. Reads take no lock and run beside each other and beside the
writer. The read pool is opened with `default_transaction_read_only`, so a write that misses the
lock fails instead of racing.

The price is that PostgreSQL gives no more write throughput than SQLite here. Writes are short
(progress, sessions, scan results), and the reasons to choose PostgreSQL are the operational ones
above. Removing the lock later means working through those cases one at a time.

A failed statement aborts a PostgreSQL transaction, where SQLite lets it go on. Code that expects
an error inside a transaction returns at once.

Running two servers on one database is still not supported: sign-in limits, stream limits and the
job workers are in the server's memory.

### Search

PostgreSQL has its own index, a table with one `tsvector` per book, built from words the server
splits and folds itself (lower case, no accents) so that the database's language settings change
nothing. Title, people, series and the rest carry the four weights. A table of words and the number
of books holding each, kept by a trigger, stands in for `fts5vocab`, so spelling correction is the
same code. Matching is the same: every typed word as the start of a word, with close spellings
added. Ranking is `ts_rank`, not `bm25`, so two books that both match may come in a different order.

### Backup, restore and moving

The one thing needed for all three is to copy every row from one engine to the other inside one
transaction, and build the search index from the books again.

- **Backup** on PostgreSQL reads a repeatable-read snapshot into a new SQLite file, which is checked
  like any backup. Snapshots, their schedule, encrypted copies and the management API work
  unchanged, and no PostgreSQL tools are needed in the image.
- **Restore** with `SHELFPHONIC_DATABASE_URL` set loads such a file into PostgreSQL in one
  transaction. The server must be stopped, which an advisory lock that every running server holds
  shared proves. What was in the database is first written to the data folder.
- **Moving** an installation is a restore: back up with SQLite, set the URL, restore. The same way
  leads back.

The rows pass through the server, so a backup costs time in proportion to their number. An operator
with a large database can use `pg_dump` or physical backups beside these.

### What the two hold differently

PostgreSQL text cannot contain NUL. The query layer writes U+FFFD in its place, rather than
dropping it, so that no name turns into another. PostgreSQL also refuses index entries above about
2,700 bytes. Sort keys and names read from tags are kept within 1,000 bytes each, and an episode's
identifier within 2,000.

### Testing

The integration suite runs on PostgreSQL when `SHELFPHONIC_TEST_DATABASE_URL` names a server, with a
database made for each test server. CI runs it on PostgreSQL 16 and 18 as well as on SQLite.

## Consequences

- A path or a feed address longer than about 2,600 bytes can be kept by SQLite but not by
  PostgreSQL, where adding it fails.
- Two schemas to keep in step. The comparison test and running the whole integration suite on both
  engines in CI are what hold them.
- A query with something new that only SQLite understands fails on PostgreSQL only; the CI run is
  where that shows.
- PostgreSQL 16 or later, with ICU, which the official images have.
