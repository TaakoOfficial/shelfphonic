# 0040: Administrator dashboard

**Decision.** Administrators get a page, **Activity, Server**, and one endpoint,
`GET /api/v1/dashboard`, that show what the server is doing and how it is. Every figure is counted
by the server or read from the operating system. What can't be measured is `null` in the API and
said to be unmeasured on the page. Nothing is estimated.

**Playback** is noted where the stream limit already takes places (`streams.rs`), now for every
account: the sign-in, what it plays, and when it was last heard of. It is held in memory only and
forgotten two minutes after it was last heard of. The format, whether it is converted and where it
comes from are noted on each response by whatever makes it, and bytes are counted as they are
sent. The title is not shown: it isn't needed to run a server. A player fetches ahead, so the
rate of one playback is how fast it was sent, not how fast it is heard, and a browser that already
has the whole file sends nothing while it plays. Its reports every half minute keep it listed.

**Bandwidth** is the bytes of every response body, sampled every five seconds. Headers, TLS and
what the server itself fetches are not in it.

**The machine** is read with [sysinfo](https://github.com/GuillaumeGomez/sysinfo), with only its
`system` and `disk` features. The standard library has no way to ask for free disk space, or for
memory and processor use outside Linux, and `unsafe` code is forbidden here. In a container those
processor and memory figures are those of the host, so on Linux the limits of the server's own
control group are read as well, from `/proc` and `/sys/fs/cgroup`, for cgroup version 1 and 2: the
processors allowed (the smaller of the CPU quota and the cpuset), the memory limit and the memory
in use without the page cache that can be given up. The tightest limit of the group and the ones
above it counts. A figure is shown only when it is below the host's. Where the system gives no answer, such as for
a disk that is a network share on Windows, the page says so.

**Storage** is asked for its health when the dashboard is opened, at most once a minute, with five
seconds to answer, so nothing is sent to a bucket or a WebDAV server while nobody looks. A failed
probe counts towards leaving a source alone, like any other failed request.

**Cache hit rate** counts requests for a local copy of a remote file since startup. Playing
straight from storage does not use the cache.

**What is kept.** One row for each minute in which something was sent, and one for each failed
request: time, method, route pattern, status, error code and whether it was about playing. No
account, book, address, client or query. `SHELFPHONIC_HISTORY_DAYS` (7, at most 90, 0 for none)
says for how long, and no more than 1000 failures are kept. A `401` is not recorded: it is how a
sign-in token that has run out is renewed.

**Who sees it.** Administrators, signed in. Not API keys, which don't reach accounts, and not an
administrator still held back for want of a second factor. Answers are `no-store`.

**Prometheus** keeps naming nobody. It gained one counter,
`shelfphonic_http_response_bytes_total`, and there is a
[Grafana dashboard](../installation/grafana-dashboard.json) for it.

**Left out.** Charts over time on the page (Grafana does that), titles, client addresses, a history
of who played what (each person has their own), and alerts.
