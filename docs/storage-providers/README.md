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
| S3-compatible | Implemented. Tried against Versity Gateway; not yet against Amazon S3 itself |
| WebDAV, authorized HTTP | Phase 3 |

**Outbound rules.** A remote provider connects only through `Outbound`: public addresses, plus
private networks the person running the server lists, which is where a NAS or a MinIO server
usually is. Link-local addresses are refused even then.

**S3.** Keys are always required, so the client never asks a cloud provider for some. A bucket
that can't be listed makes the provider unavailable, never its files missing. Every page of a
listing is checked, because an answer that isn't one, or is cut off, would otherwise pass for an
empty or smaller bucket. A name that can't be used on this system marks its folder unreadable.

**Cache.** `Cached` wraps a remote provider and gives it a `local_path`: the object is downloaded
once, checked for length, and kept until space is needed. A changed object gets a new copy. Two
requests for the same file wait for one download. Playing and downloading don't use it. When a
copy can't be had, a scan leaves what it knows about that book unchanged.

**Scanning** doesn't download audio. The fingerprint is made from two ranged reads, and FFprobe is
given an address on the loopback interface that passes its range requests on to the provider. If a
file doesn't arrive whole, what FFprobe made of it is thrown away. EPUBs and cover images are
fetched into the cache.

Still to come: a circuit breaker for a server that is down.

**Local provider.** Symbolic links are not followed when listing. On read, the resolved
path must still be inside the resolved root.
