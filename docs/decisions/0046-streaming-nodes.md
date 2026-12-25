# 0046. Optional streaming nodes

## Context

One server answers requests and sends every byte. Someone with a second machine near their
listeners, or whose main machine has a slow uplink, wants another one to send the audio. A
household install must stay one process with no new settings.

What the server enforces while it sends a file decides what a second sender has to do:

- Permissions are checked per request: library access, age rating, account state, sign-in.
- Stream limits hold a place per thing per sign-in, and cut a response off when it is taken.
- The monthly transfer limit and suspension cut off what is already being sent, and a
  bandwidth limit paces everything through one queue.
- The dashboard and metrics count the bytes as they leave.

All of that state is in the primary server's memory and database.

## Decision

### The primary decides, a node only sends

A streaming node is the same program, run as `shelfphonic node`. It has no database, no account
data and none of the server's keys. It is given a token of its own, the address of the primary,
and the media folders, mounted read-only.

A client asks the primary, as before. After all the usual checks, and after taking its stream
place, the primary may answer `307 Temporary Redirect` to a node in place of the file. The
address is `<node>/media/<ticket>`.

The node asks the primary to **open** each request. The primary runs the checks again and says
which file to send. While it sends, the node **reports** twice a second how much has gone, and
the answer names the transfers to cut off. So a node holds no rule of its own:

| Rule | How it holds on a node |
| --- | --- |
| Library access, age rating, account state, sign-in ended | Checked at open and at every report |
| Stream limits | The place is taken at the redirect and again at each open; bytes keep it, losing it cuts the transfer |
| Suspension, monthly transfer limit | Checked at open and at every report |
| Bandwidth limit | Nothing is redirected while one is set, and setting one ends node transfers; the primary's one queue paces everything |
| Conversions at once | A node conversion takes the same count, and each node also has its own number |
| Statistics, dashboard, metrics | Reported bytes are counted like bytes sent here |
| Progress and history | Unchanged: clients report to the primary, never to a node |

A node that hears nothing from the primary for ten seconds, or can't get a report to it for that
long, cuts off everything it is sending. Long reports go in parts. One address may have 8 requests
open at once and one account 64, and an address for a conversion may be opened 20 times. An
address signed with a key the node doesn't hold makes it ask for keys at most once a second.

### The signed address

A ticket is `v1.<key>.<node>.<grant>.<file>.<expires>.<mac>`, with a keyed BLAKE3 MAC. It names
one file for one node until one time, and holds no path, account or credential. The grant is a
random identifier the primary keeps in memory with who asked for what.

Each node has its own key, derived from a secret the primary makes at start and never writes
down. A node is told its key in the answer to its heartbeat. The secret is replaced on a
schedule, at least as long as a ticket lives, and the one before it keeps working until the
next replacement. An administrator can replace both at once, which ends every address in use.
A node can't make an address that another node accepts.

Tickets live ten minutes (`SHELFPHONIC_NODE_URL_SECONDS`). The time limits when a request may
*begin*; a transfer in progress is governed by the reports. A player that kept the node's
address and comes back to it late is refused, and asks the primary again.

### Which clients are redirected

Only playing audio, and only when all of these hold:

- the file is in a library folder on a disk (not S3 or WebDAV, not a podcast episode);
- the request is a `GET` without an `Authorization` header;
- if it was authenticated by cookie, the node's host name differs from the one the request used;
- there is no bandwidth limit, and the request didn't ask for `?direct=true`.

A client that sends a header might send it again to the address it is redirected to, and a
node must never be given one. Cookies are kept by host name whatever the port, hence the third
rule: a node has to have a host name of its own.

Everything else stays on the primary: downloads, books and comics, covers, ZIP archives,
podcast episodes, audiobook tool output, the API.

### Routing and failover

A node sends a heartbeat every two seconds with the primary's folders it can read and its free
conversion places. It is used while it was heard from in the last seven seconds. Among the
nodes that can serve a file, the one with the fewest transfers is chosen.

Regions are networks. A node may list the client networks it serves. A client inside one gets
those nodes; otherwise the nodes that list none; otherwise the primary. There is no
geolocation.

Failover has four parts, and each ends with the primary serving the file itself if nothing
else can: a node that stops heartbeats drops out; a node that stops cleanly says so; a client
that comes back for a file whose node never asked about it is sent elsewhere; and the web
player asks for `?direct=true` when a node's address failed twice.

The player learns that there are nodes from `GET /api/v1/instance`, and without them makes no
extra attempt. A browser retries a dead address for some time before it reports the failure
(about half a minute in Chromium), and playback waits that long.

The primary itself is still one server. Nodes don't make it redundant.

### Transcoding workers

A node with `SHELFPHONIC_NODE_TRANSCODES` above 0 and FFmpeg also converts: the MP3 stream for
browsers and the HLS segments for apps. The primary keeps the playlists and probing, and
converts itself when no node has a free place.

### The node API

`/node/v1` on the primary's listener: `heartbeat`, `open`, `report`. It answers 404 unless
nodes are configured, and takes only a node's token. Nodes are listed in a JSON file
(`SHELFPHONIC_NODES`) with a name, the address clients use, a token and optional networks.
Changing the file takes a restart.

The web client's security policy names the nodes' origins, so that the browser may play from
them.

### CDNs

A cache that answers on its own would serve a file after the sign-in had ended or the limit
was reached, so media is never cacheable (`private, no-store`). A CDN can stand in front of a
node as a pass-through, for its network and its TLS, and the node's address in the file is then
the CDN's. There is no other integration.

## What is not done

- Files in S3 or WebDAV are served by the primary. A node has no storage credentials.
- Caching at a CDN edge, for the reason above.
- Geolocation, and more than one primary.
- Downloads and offline copies, books and podcasts go through the primary.
- A native app that authenticates playback with an `Authorization` header is not redirected.

## Consequences

- A node is trusted with the media it has mounted, which it could read and send to anyone, and
  to say honestly how much it sent. It can't reach accounts or the database, or act as anyone.
  Reported bytes are capped at the size of the file, or for converted audio at what its length
  could take, so a node can't use up the transfer limit with one request.
- Cutting a transfer off takes up to about a second, during which bytes still go out.
- Each kind of thing being sent costs a database read at every report.
- Grants and transfers are in memory. Restarting the primary ends node transfers, and players
  ask again.

Rejected: nodes with a copy of the database or the signing keys (a stolen node would be a
stolen server); signed addresses that nodes check without asking (nothing could be revoked
before they expire); the node proxying the whole API (every request and credential would pass
through it).
