# 20. WebDAV folders, and leaving failing storage alone

Date: 2026-12-23. Status: accepted.

## Context

A library could be on the server or in an S3 bucket. Many people keep files on a NAS or a
cloud service that offers WebDAV and not S3. And a remote source that is down was asked again
for every file: a scan waited through one failure after another, and every player that tried a
book added to the queue.

## Decisions

**WebDAV is another `StorageProvider`,** so scanning, fingerprinting by parts, the cache,
ranged playback and delivery are the same as for S3. Only `PROPFIND` and `GET` are sent.

**Folders are listed one level at a time** (`Depth: 1`). `Depth: infinity` is refused by many
servers and puts no bound on one answer. An answer is limited in size, depth of XML, namespace
declarations and length of values; a listing in folders, files, depth and time.

**The answer is not trusted.** Only a name directly inside the folder asked about counts,
judged by the decoded path of its `href`. The host in an `href` is ignored and never connected
to: request addresses are built from the address the administrator gave. An answer without an
entry for the folder itself is incomplete. Anything that can't be listed whole or used here
is reported as unreadable, so a scan takes nothing there for deleted.

**Redirects** are followed for downloads, at most three, each checked by the outbound rules,
never from HTTPS to HTTP. The password is sent only to the configured scheme, host and port,
so a redirect to a file host does not get it. A listing is only redirected to the same
address with a slash added; anything else asks the administrator to enter the new address.

**Only Basic authentication,** over HTTPS, or over HTTP to a network listed in
`SHELFPHONIC_OUTBOUND_ALLOW`. The user name and password are encrypted like S3 keys. Digest and
client certificates are not supported.

**A server that ignores `Range`** is noticed at its first whole answer. From then on a part is
served from a cached copy of the file, so that seeking doesn't fetch the whole file each time.
A file larger than the cache is skipped through as it arrives.

**A circuit breaker** (`Guarded`) wraps S3 and WebDAV. After five failures in a row of one kind (the same file counts once)
(finding out about files, or downloading them) the location is left alone for 30 seconds, then
one request is let through; each failed trial doubles the wait, up to 10 minutes. A missing
file or a refusal for one file is an answer and not a failure. While left alone, requests fail
with `StorageError::Resting`, which like any outage never marks a file missing. A scan someone
starts, or a new sign-in or keys, tries at once. The state is in memory and a restart forgets it.

**Downloads into the cache** are limited to four at a time, and one that has begun finishes even
if whoever asked stops waiting, so that a player that retries does not restart it.

## Consequences

- Scheduled scans respect the wait; a manual scan does not.
- A WebDAV file is recognised as changed by its size and modification time. A server that
  reports neither a time nor a different size for a changed file is not noticed.
- The container test runs against rclone 1.70.3 with Basic authentication over loopback HTTP.
  It checks sign-in, escaped paths, scanning, seeking and recovery after an outage. In a separate
  local HTTPS check, Shelfphonic refused an untrusted certificate and scanned the library after
  the test CA was mounted in the container. Nextcloud, ownCloud, Apache `mod_dav`, nginx and
  Synology still need testing.
