# 0031. Encrypted backups in an S3 bucket or a WebDAV folder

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

Other services than S3 and WebDAV are reached through the folder and a sync tool.

## A WebDAV folder

A third, equally independent place, for the many who have a Nextcloud or a NAS and no bucket. It
reuses the WebDAV client of libraries, with its outbound rules, sign-in and messages.

**Set in the web interface.** Unlike the bucket, the address, user name and password are entered
by an administrator under **Settings, Backups** and the password is sealed with `secrets.key`, as a
library's is. It is never returned, and has to be typed again when the address or user name
change. API keys don't reach it, and changes are in the audit log. The public key and the schedule
stay in the environment, so nothing can be sent until the person with the machine has set both.

The cost, compared with the bucket: someone who takes over an administrator's account can send
future copies elsewhere or stop them. They get only what is encrypted to the owner's key, and that
account can already download the database from the server, so nothing new can be read.

**Writing.** The file is sent under its name with `.part` added, moved into place, and its size
read back, so a copy that is cut off is never taken for a whole one. Redirects are not followed.
An upload has six hours. There are no chunked uploads, so a server or proxy that limits the size
of one request limits the size of the database that can be sent. Retention removes only files
with our names from that folder, and can be turned off.
