# 0031. Encrypted backups in an S3 bucket

## Context

[ADR 0025](0025-scheduled-backups.md) chose a second folder over uploading to a service, so that
the server held no credentials. Many servers have no second drive, and mounting a bucket as a
folder needs extra software and privileges that a container shouldn't have. Libraries already
reach S3, so the client, its network rules and its tests exist.

## Decision

A bucket is a second, optional place for the encrypted copies, beside the folder. It takes the
same public key, and nothing unencrypted is ever sent. The two are independent: one that fails
does not hold back the other.

The credentials come from the environment, like the rest of the backup settings, and not from the
web interface. Taking over an administrator's account therefore does not redirect backups or
reveal the keys. The endpoint goes through the same outbound rules as a library's bucket.

The snapshot is encrypted to a temporary file beside it and then sent, so that the size is known
and a retry sends the same bytes. Above 8 MiB it is a multipart upload, one part at a time, which
is aborted on failure. The object appears only once it is whole.

Retention follows the folder's: the same count and names, objects in that folder of the bucket
only, after the new copy is there. It can be turned off, so that a key without permission to
delete still works and the bucket's own rules expire copies. Deletions are sent one at a time,
because not every compatible server takes the bulk request.

The library provider stays read-only in behaviour. The writing methods are on the S3 type, not on
the storage trait, and only the backup worker calls them.

## Consequences

The server now holds a credential that can write to the backups, and by default delete them.
Whoever takes over the machine has it. Encryption keeps them unreadable, not safe from removal;
a key without delete permission with versioning or object lock does that, and the installation
guide says so.

Only S3 is supported. Other services are reached through the folder and a sync tool.
