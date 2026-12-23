# Storage providers

A provider exposes a tree of read-only objects addressed by **keys**: relative,
`/`-separated UTF-8 paths such as `Ursula K. Le Guin/The Dispossessed/01.mp3`.
`ObjectKey` can only be built from a valid key, so `..`, absolute paths, drive letters
and NUL bytes are rejected before any provider sees them.

| Operation | Purpose |
|---|---|
| `capabilities()` | What the provider supports, so callers never guess |
| `health()` | Is the root reachable right now? |
| `list()` | Stream every object, reporting unreadable folders instead of hiding them |
| `stat(key)` | Size and modification time; doubles as an existence check |
| `read(key, range)` | Stream bytes; a range is served without reading what precedes it |
| `local_path(key)` | A real path, when there is one. FFmpeg uses it |

Errors distinguish `NotFound` (the object is gone) from `Unavailable` (the provider
is). Only the first can ever lead to a file being marked missing.

There is no write operation. Writing will be a separate trait that an administrator
enables per location, so a read-only source cannot be written to by mistake.

| Provider | Status |
|---|---|
| Local filesystem, including mounted shares | Implemented |
| S3-compatible, WebDAV, authorized HTTP | Phase 3 |

Remote providers will add a disk cache with single-flight fetches, retry backoff and a
circuit breaker as wrappers around the trait. Probing a remote file will need a ranged
reader for FFmpeg, because `local_path` returns nothing there.

**Local provider.** Symbolic links are not followed when listing. On read, the resolved
path must still be inside the resolved root.
