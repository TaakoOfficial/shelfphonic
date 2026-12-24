# 0025. Verified local database snapshots

## Decision

A single worker in the server takes [scheduled backups](../installation/README.md#scheduled-backups)
when the operator sets an interval. It waits for setup to finish. An empty installation
must never displace a backup during recovery.

Manual, scheduled and pre-migration backups share the same writer. SQLite takes a consistent
copy with `VACUUM INTO` in a private temporary file beside the destination. The writer opens
the copy read-only and runs the same checks as restore, including foreign keys and the
database version. It flushes the file and publishes it without replacing an existing path.
An interrupted operation may leave a temporary file. The scheduler ignores it.

The scheduler reads its last start time from the names in the reserved `backups` folder.
That keeps the schedule independent of the live database, which can go back in time during
a restore. On restart it verifies a recent copy before counting it as current. When overdue,
it takes one snapshot. A failed attempt leaves previous copies in place and retries in five
minutes. The worker finishes each attempt before starting another.

Retention runs only after publication. It considers regular files whose names exactly match
the scheduler's timestamp and UUID format, ignores future dates and skips symbolic links.
Keep this directory private to one instance. Operators should store manual copies elsewhere.

## Encrypted copies

A second folder can receive each verified snapshot, encrypted with
[age](https://age-encryption.org). A folder was chosen over uploading to a service: anything that
can be mounted or synced works, with no credentials for the server to hold. The format is a
published one with its own tools, so recovery does not depend on Shelfphonic. Only a public key is
accepted, and only encrypted copies are written there, so whoever takes over the server or the
drive cannot read them. [ADR 0031](0031-backup-uploads.md) later added a bucket as a second place.

A copy is written under a temporary name and renamed when whole. A missing copy is made again from
the latest snapshot, so a drive that was away catches up with that one. The server cannot decrypt
a copy, so it cannot verify one after writing; the snapshot it encrypts has been verified.
Retention there follows the same count and the same names, after a copy has been written. A
temporary file left by a killed process starts with `.incoming-` and is not removed automatically.

## Consequences

The schedule defaults to off because each snapshot takes roughly another database's worth
of disk space. A large database also needs time and I/O for the integrity check. The server
reports failures in its log and exposes [backup metrics](../configuration/README.md#metrics).

The snapshots are ordinary SQLite files. They contain private records. The operator handles
encryption of the data folder, where the copies go from their folder, configuration, keys and
media separately. A successful
local check cannot establish whether a different host has the keys or media needed to
recover the installation. The container test restores a snapshot, signs in and checks the
library against its original media volume.
