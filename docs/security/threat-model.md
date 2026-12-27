# Threat model

## What is protected

Accounts and sessions; private reading history; the media itself; the host's
filesystem; the keys to remote storage.

## Who might attack

1. **Anonymous internet user**: self-hosted servers are often exposed directly.
2. **Ordinary account holder** reaching for other libraries, users or admin rights.
3. **Author of a malicious file** that the scanner parses.
4. **Malicious website** open in a logged-in user's browser.

An administrator is trusted with everything the server process can read. Someone with
shell access to the host is out of scope.

## Threats and controls

| Threat | Control | State |
|---|---|---|
| Password guessing | Argon2id; attempts limited per client address and per account; same work done for unknown users | Done |
| Theft of a password a reading app keeps | A generated app password, not the account's: opens the OPDS catalogue only, read-only, stored hashed, revocable alone, gone when the account password changes; see [ADR 0011](../decisions/0011-opds.md) | Done |
| The server page showing accounts, devices or paths to someone else | Administrators only, closed to API keys, `no-store`; titles are not shown; what is kept names no account, book or address; see [ADR 0040](../decisions/0040-administrator-dashboard.md) | Done |
| Failed requests used to fill the disk | 200 waiting at most between writes, 1000 rows kept, for a set number of days | Done |
| Guessing app passwords | 80 random bits; failures limited like sign-ins | Done |
| Borrowed session leaving a lasting way in | Making an app password asks for the account password | Done |
| Theft of what KOReader keeps or sends | Its own app password, never the account's: opens progress sync only, stored hashed, revocable alone; see [ADR 0021](../decisions/0021-koreader-sync.md) | Done |
| A device reporting books or places it shouldn't | Matched only to books its owner may see; a place in anything else is linked to nothing | Done |
| A KOReader password used to load the server or fill the disk | 120 requests a minute, 16 KiB bodies, bounded fields, 5000 places a person | Done |
| Hostile metadata breaking out of an OPDS feed | All text escaped; characters XML forbids are dropped | Done |
| Stolen or reused password | Optional two-step sign-in with an authenticator app (RFC 6238); see [ADR 0012](../decisions/0012-two-factor.md) | Done, opt-in |
| Taking over an account through the sign-in provider | Accounts are found by issuer and subject only, never by username or email; only the signed-in owner can link, after the password and a code; new accounts are off by default and never reuse an existing one; see [ADR 0016](../decisions/0016-passkeys-and-openid-connect.md) | Done |
| Forged, replayed or misdirected ID token | Validated by the openidconnect library: signature (public-key only), issuer, audience, expiry, nonce; PKCE and `state`; each trip is tied to one browser and used once | Done |
| Provider used to skip the second step | The two-step code is still asked for after the provider | Done |
| The provider address used to reach the private network | Guarded client with its own allow list; no redirects; plain http only to listed addresses; size and time caps; eight exchanges at once | Done |
| Phishing of passwords and codes | Optional passkeys, which work only on the configured address and verify their holder | Done, opt-in |
| Passkey challenges used to exhaust the server | Held in memory, ten per client and 2000 in all, for ten minutes, used once; failures limited per client | Done |
| Borrowed session adding a passkey or provider link | Asks for the password, and a code where there is one; an account without a password must have signed in within ten minutes | Done |
| Guessing the six digits | Five wrong codes lock them for ten minutes, doubling to a day; counted per account and kept across restarts | Done |
| Replaying a code that was seen | Each time step is accepted once; recovery codes are deleted when used | Done |
| Secrets of authenticators read from a copy of the database | Encrypted with `secrets.key`, bound to the account; recovery codes of 80 bits stored hashed. Without the key, codes are refused, not skipped | Done |
| Phone apps used to skip the second step | The app sign-in wants the code typed after the password, and refuses a password alone | Done |
| Guessed or stolen administrator password | Optionally, administrators can change nothing until they have two-step sign-in or signed in with a passkey; see [ADR 0030](../decisions/0030-admin-second-factor.md) | Done, opt-in |
| Stolen session used to change the second step | Setting up asks for the password; turning off and new recovery codes ask for the password and a code; administrators can't reset their own | Done |
| Metrics telling outsiders about the server | Off unless a token of 16 characters or more is set; compared in constant time; counts only, with no names, paths or addresses | Done, opt-in |
| Password hashing used to exhaust CPU or RAM | Concurrent hashes capped; password length capped; costly imported hashes refused | Done |
| Stolen refresh token | Single use, stored hashed; replaying an old one revokes the session once its successor has been used | Done |
| Stolen access token | 15 minutes, and the session is checked on every request, so revocation is immediate | Done |
| Someone else completes first-run setup | Optional `SHELFPHONIC_SETUP_TOKEN`; setup is atomic and closes for good | Done, opt-in |
| CSRF | Changes need a bearer header; cookies count only for `GET`/`HEAD`; `SameSite=Strict` | Done |
| XSS from metadata | Descriptions reduced to plain text at import; Svelte escaping; CSP with no inline script; `nosniff` | Done |
| Reading across libraries | Catalog queries all take the caller's scope; covers and files included; 404 instead of 403 | Done |
| Path traversal | Validated key type, then resolved-path containment check | Done |
| Admin session used to read arbitrary host folders | Optional `SHELFPHONIC_MEDIA_ROOTS` allow-list | Done, opt-in |
| A narrated book naming other files or addresses, or huge recordings | Overlay links must stay inside the archive; recordings are archive entries with an audio name, capped in size, unpacked no more than is sent; see [ADR 0048](../decisions/0048-read-along.md) | Done |
| Decompression bomb in EPUB | Every entry read has a hard byte cap regardless of declared size; nothing is extracted to disk | Done |
| Hostile or oversized backup to import | Administrators only; the upload and the database inside have no fixed size cap, and each is held to the storage limit, if one is set, by the bytes counted rather than the size declared; opened read-only with untrusted schema functions off | Done |
| A backup drive or synced folder that others can read | Scheduled copies sent there are encrypted to a public key; the server holds no key that opens them; see [ADR 0025](../decisions/0025-scheduled-backups.md). Manual backups and the snapshots in the data folder are not encrypted | Done, opt-in |
| A backup bucket, or the key to it, in the wrong hands | Only encrypted copies are uploaded. The key comes from the environment, is not stored or logged, and the endpoint follows the outbound rules; see [ADR 0031](../decisions/0031-backup-uploads.md). A key that may delete can destroy the copies, so the guide describes running without that | Done, opt-in |
| Password hashes in an uploaded backup | Only its database is kept, until imported or discarded, an hour at most; removed at start | Done |
| Import used to widen someone's access | Rules in [ADR 0008](../decisions/0008-import.md); every new account is in the preview and the audit log | Done |
| Script in a book, taking over the reader's session | The chapter is never shown as sent: a new page is built from an allow-list, in a frame that can't run scripts. Entries are sent only as plain text or images, with `sandbox; default-src 'none'` in case one is opened by itself; see [ADR 0010](../decisions/0010-reading.md) | Done |
| Markup smuggled through an FB2 | The server writes the pages itself: only named elements, with all of the book's text escaped; they are then rebuilt like an EPUB chapter; see [ADR 0027](../decisions/0027-fb2-reading.md). The file, its nesting and its elements are capped, also for one unpacked from a ZIP | Done |
| Damaged or hostile MOBI and AZW3 structures | Every offset and length is checked, the text is capped at 32 MB, each record at 64 KB, index entries, chapters and the work of putting them together are capped, and protected books are refused; see [ADR 0028](../decisions/0028-mobi-reading.md) | Done |
| A book calling out to the internet | Only pictures from inside the book are given an address; stylesheets keep typography and nothing that loads; links out of the book don't open. The app's content security policy is unchanged and allows its own origin only | Done |
| Someone else reading or changing a person's notes | Every query is for the signed-in account and the libraries it may open; there is no parameter to name another, for administrators either; see [ADR 0034](../decisions/0034-annotations.md) | Done |
| A book's words doing something once highlighted or exported | Quotes and notes are shown as text only; the Markdown export escapes the book's words and title so they can't become a picture, link or markup | Done |
| Annotations used to fill the disk or slow the reader | 2000 a person and book, with caps on quotes, notes and names | Done |
| A file uploaded as a font that is something else, or is made to harm a font parser | Container and required tables are checked, unpacking is capped, and only its owner can fetch it, as an attachment with `nosniff` and `sandbox; default-src 'none'`. It reaches the page as bytes for `FontFace`, with the content security policy and frame sandbox unchanged; the browser's font sanitiser checks glyphs; see [ADR 0036](../decisions/0036-reading-comfort-and-goals.md) | Done |
| Fonts used to fill the disk, or one person reading another's | 5 MB a file and 10 an account, counted in the same statement that stores one; every query is for the signed-in account; API keys don't reach them | Done |
| Oversized EPUB or CBZ read in the browser | At most 50,000 entries, a cap on every entry read and on the pages of a comic; a picture is sent only if its first bytes say it is one | Done |
| Hostile RAR archive in a CBR | A reader with no `unsafe` code; only single-file archives; caps on entries, on each page and on decoder memory; checksums verified; nothing is unpacked to disk; see [ADR 0029](../decisions/0029-cbr.md). The library is new | Done |
| Hostile 7z archive in a CB7 | A container reader of our own and an LZMA decoder built without `unsafe` code; caps on the header, entries, each page, decoder memory, archives unpacked at once and data unpacked to reach a page; no recursion; panics are caught; checksums verified; nothing is unpacked to disk; see [ADR 0039](../decisions/0039-cb7.md). The reader is new and not fuzzed | Done |
| Recommendations or the home page showing books of libraries someone can't open | Every book, yours and suggested, and every count comes from the same scoped query as other lists; a layout is only the signed-in account's; see [ADR 0038](../decisions/0038-home-and-recommendations.md) | Done |
| Hostile PDF read for its details | A small reader of our own: references are followed one step, nesting, tables, objects and unpacked streams are capped, and only the information dictionary and page count are read; see [ADR 0026](../decisions/0026-ebook-details.md) | Done |
| Hostile PDF | Drawn by pdf.js with no document scripts, forms or WebAssembly, and a cap on picture size; links and annotations aren't shown | Done |
| Copies kept in a browser seen by the next person to use it | Removed on sign-out, when the sign-in ends and when another account signs in; the service worker answers only for the account that owns them; see [ADR 0017](../decisions/0017-offline-copies.md) | Done |
| Play queue, which names books and episodes, seen by the next person to use the browser | Kept per account and shown only to it; removed on signing out from the account page. Opening an entry asks the server, which applies the account's access | Done |
| Keeping copies after access is taken away | Checked against the server when the app opens, reconnects or renews its sign-in; removed if the library or *Download files* is gone. A device that stays offline keeps them | Done |
| Hostile content in a kept copy | The reader rebuilds kept chapters as it does the server's. The service worker answers only page requests, with `sandbox; default-src 'none'`, `nosniff` and audio, raster picture, PDF or plain text types only. The app's content security policy is unchanged | Done |
| XML entity expansion | The parser does not expand custom entities | Done |
| Seeing what someone else listened to or finished | Statistics are only ever those of the signed-in account; there is no parameter to name another | Done |
| Smart collections used to see into other libraries | Their books come from the same scoped query as every list; rules name one library the viewer can see | Done |
| Search or saved rules used to exhaust the server | Words and conditions are capped; correcting a spelling reads the index's words, two at a time | Done |
| Image bomb | Dimension and allocation limits before decode | Done |
| A PDF made to attack its renderer | The server draws no PDF itself. `pdftoppm` does, as its own program through the media tool launcher: the same confinement as FFmpeg, 1 GiB of memory, 30 seconds, output capped and decoded again by the server; see [ADR 0026](../decisions/0026-ebook-details.md#pdf-covers) | Done, partly on Windows and macOS |
| Fonts and MOBI compression made to exhaust the server | WOFF and WOFF2 unpack to no more than they state, 32 MiB at most. HUFF/CDIC is bounded in phrases, depth, cycles, output and work | Done |
| Hostile audio container | FFprobe and FFmpeg run in their own processes through one launcher: demuxer and protocol allow-lists (`file` only, or loopback `http` only for a remote file), time, output and allocation caps, a cleared environment and an empty working folder; see [ADR 0024](../decisions/0024-media-tool-launcher.md) | Done |
| A media tool taken over by a file, reaching the database, keys, other books or the network | Linux limits reads to system paths and the open input with Landlock, including on Docker Desktop shares. Seccomp blocks new processes and sockets (except TCP for a remote file). Windows and macOS have neither | Done on Linux, as far as the kernel allows |
| A file that makes a tool use up memory, CPU or disk | Unix: caps on address space and CPU time, no file may grow. Windows: only the caps above | Done, partly on Windows and macOS |
| Other programs reading a remote file through the address a scan opens | Loopback only, at a random 256-bit path, closed once the file is read. Someone with a shell on the host could see the path, which is out of scope | Done |
| Hostile audio while converting it | The same launcher and limits as for reading; output goes to one listener with no size cap, nothing is written to disk | Done |
| Converting used to exhaust the server | Signed-in people with access to the book only; a limit on conversions at once; one is ended when nothing is read for 10 minutes | Done |
| Converted segments for apps used to exhaust the server | Only through an open playback session; the same limit on conversions; three in hand per account; each at most 20 seconds of audio, with a time limit and an output cap | Done |
| Show notes running as markup in an app | Apps show descriptions as HTML, so the server escapes all text and links only `http(s)` | Done |
| Spoofed `X-Forwarded-For` | Ignored unless the peer is in `SHELFPHONIC_TRUSTED_PROXIES` | Done |
| Leaked playback address | Random, opens one book's or episode's audio, dies with the sign-in, on close or after 24 idle hours; see [ADR 0007](../decisions/0007-app-api.md) | Done |
| Access token in an address | Accepted only for files; 15 minutes | Done |
| Secrets in logs | Tokens, passwords, app passwords, playback addresses and query strings are never logged | Done |
| Vulnerable dependency | `cargo deny` and `pnpm audit` in CI | Done |
| Hostile WebDAV server | Answers limited in size, XML depth, namespaces and value length, no document types; listings limited in folders, files, depth and time; only names directly inside the folder asked about; addresses in answers never connected to; errors carry status codes, never the server's text | Malformed responses tested with stand-ins, normal operation with rclone |
| WebDAV password taken on the way | Sent only to the configured scheme, host and port, not along redirects elsewhere; over plain HTTP only to listed networks; encrypted in the database like S3 keys | Done |
| A source that is down or failing tying up scans and players | Circuit breaker per location; at most four cache downloads at once; an outage never marks files missing | Done |
| SSRF through feeds, covers, remote sources | One guarded client: public addresses only, plus networks the operator lists; never link-local or known cloud metadata addresses; names checked at each connection; no proxies. The client follows no redirects unless a feature allows them, and each is checked again; feeds are never followed from HTTPS to HTTP | Done for S3, WebDAV, Open Library and podcasts |
| A feed sending the server into the private network | Its own allow list, empty by default, apart from the one for S3; see [ADR 0013](../decisions/0013-podcasts.md). A device on your network with a global IPv6 address counts as public: the host firewall has to cover that | Done |
| Hostile feed, OPML file or show notes | Size, depth, field and item limits; custom entities never expanded; notes rebuilt from plain text and `http(s)` links, never shown as HTML | Done |
| Podcast server sending something other than audio | Passed on under the server's own content type with `sandbox; default-src 'none'`; web pages refused | Done |
| Podcasts used to fill the disk | A permission to subscribe or download; limits per episode and in all; bounded queue and episode list | Done |
| Streaming used to exhaust the server | 32 episodes at once, 6 to a person; let go after 10 unread minutes | Done |
| Private feed address leaking | Shown only to those who manage podcasts; left out of errors and logs; no password form accepted | Done |
| Provider credentials at rest | AES-256-GCM with a key file outside the database, bound to the row; never returned by the API or logged | Done |
| Looking up details telling an outside service about the household | Off until an administrator turns it on; only people who may edit; only what they type into the search is sent, with a `User-Agent` naming the application; covers are fetched by the server; see [ADR 0015](../decisions/0015-metadata.md) | Done, opt-in |
| Looking up many books sending much of a library to an outside service, flooding it, or writing wrong details | Same switch and permission; a person starts each run and is told what is sent (title and first author); 500 books a run, one run a person, one worker, behind single lookups; only empty fields unless chosen per book; hand edits never written; permissions checked again at each step; see [ADR 0023](../decisions/0023-matching-many-books.md) | Done, opt-in |
| A provider's answer or redirect used to reach or exhaust the server | Guarded client; caps on size and time; one request a second with a short queue; redirects only to the provider and the Internet Archive; covers decoded within limits and re-encoded | Done |
| Hostile Calibre record | The EPUB package parser: no custom entities, 8 MiB cap; descriptions reduced to text | Done |
| A source of free books telling outsiders about the household | Each off until an administrator turns it on; only people given the permission; only what they type and which book they chose are sent, under the application's name; see [ADR 0019](../decisions/0019-content-sources.md) | Done, opt-in |
| A source's answer, redirect or file address used to reach the private network | Guarded client; files only from the source itself or, for LibriVox, the Internet Archive over https; every redirect checked the same way | Done |
| A source's names used to write outside the chosen folder or over files | Each name reduced to one safe component; books assembled in a hidden folder and moved to one that must not exist; links in the way are refused; only an administrator chooses the folder, which must belong to one library | Done |
| Adding books used to fill the disk or get the server blocked | Its own permission; queue, daily, size and time limits; one book and one request at a time; a source that says to stop is left alone. There is no total quota beyond these | Done |
| A source sending something other than a book | First bytes checked against EPUB, MP3 or JPEG; web pages refused; what arrives is then treated as any scanned file | Done |
| Requests for books used to fill the database | 20 waiting for each person, every field capped, withdrawn requests deleted, none written to the audit log; see [ADR 0022](../decisions/0022-book-requests.md) | Done |
| A request used to learn about other people or libraries | People see only their own; answering is for administrators; a linked book is named only to someone who can see its library | Done |
| Theft of an API key or of the database | 256 random bits, shown once, stored hashed; optional expiry and read-only; last use shown; revocable alone, gone with a new password or a disabled account; see [ADR 0032](../decisions/0032-api-keys.md) | Done |
| A key used to take over accounts or widen its own access | Reaches only listed parts of the API, never accounts, sign-in, sessions, keys, imports or webhooks; permissions read at each request; making one asks for the password and any code | Done |
| A webhook used to reach the private network or metadata services | The guarded client with its own allow list, no redirects, time and size limits; the answer is never shown | Done |
| Forged or replayed webhook delivery | HMAC-SHA-256 over time and body; the receiver has to check both | Done, receiver's part |
| Webhooks leaking secrets or what people do | Address and secret sealed with `secrets.key`; only the host shown; no names of people, notes, reasons, errors or paths sent | Done |
| A slow or dead receiver holding up the server | Events are queued and never waited for; bounded queues, one task each, three attempts | Done |
| An account that should have ended going on | Expiry is part of the one definition of an account that may act, asked on every request by every way in; the last administrator can't be given one; see [ADR 0037](../decisions/0037-account-limits.md) | Done |
| A child's account reaching books for adults | The age limit is part of the same condition as library access, so lists, search, counts, covers, files, catalogues and app routes follow it; a limited account can't change a rating. Unrated books are hidden unless allowed. Podcasts have no rating | Done |
| Sharing an account to play more at once | Optional limit: audio goes only to a holder of a place, and is cut off when the place is taken. Not against downloads, audio already received, or one sign-in playing one thing twice | Done, opt-in, within those limits |
| Taking over an account through password recovery | 256-bit links, stored hashed, single use, 30 minutes, dead after a password or address change; built only from the configured public address; token after `#`; the two-step code still asked; off and expired accounts excluded; see [ADR 0041](../decisions/0041-outgoing-email.md) | Done |
| Finding out which accounts exist through recovery | Same answer for any input, looked up after answering; limited per client address | Done |
| Someone who had the account keeping a way in after a reset | Sessions, app passwords and API keys revoked; without two-step sign-in, passkeys and the provider link removed too | Done |
| Recovery used to flood a mailbox | Three links an account an hour, ten-minute limit per client address, bounded work | Done |
| A recovery address planted by someone else | Set only by the signed-in owner with password and code, and confirmed by a mailed code; removed when an administrator sets the password; shown when the owner changes their password, and removed unless they keep it | Done |
| Text from users or books adding recipients or headers | Addresses are one plain address; control characters and line separators removed before any header; attachment names reduced to allowed characters | Done |
| The mail server setting used to reach the private network or capture its password | Outbound rules with their own list, checked on the resolved address; TLS with certificate checking; no fallback to plain text; a kept password is not sent to a changed server | Done |
| Sending books one may not have, or to flood an address | Library, age limit and download permission checked when asked and again when sent; own devices only; size, hourly, daily and waiting limits; a removed device gets nothing more | Done |
| Slow mail server holding up the server | Bounded queues, never waited for, time limits, three attempts | Done |
| A made-up bounce report used to stop someone's mail | Believed only with the `Message-ID` of a letter sent to that address in the last 30 days; only codes about the address itself block; the person or an administrator can clear it | Done; whoever received the letter can still forge a report about their own address |
| A hostile message in the bounce mailbox | Only messages marked as delivery reports are fetched, at most 256 KiB each and 200 at a time, within two minutes; nothing in them is shown as markup | Done |
| Backup copies sent elsewhere by a taken-over administrator | Only encrypted files are ever sent, to a key set on the machine; the change is in the audit log; a kept password is not sent to a changed address | Accepted: they can redirect or stop WebDAV copies |
| Audio tools used to change or destroy the media | Sources are only opened to be read; new files are built in a hidden folder of the output folder and renamed to a folder that did not exist; every path part comes from a cleaned name; see [ADR 0042](../decisions/0042-audiobook-tools.md) | Done |
| A file that takes over FFmpeg while a new file is made | Decoding and encoding can write no file. Only putting together writes, one new file up to a size limit; on Linux Landlock allows that file alone | Done on Linux, as far as the kernel allows |
| Audio jobs used to exhaust the server, or reach other books | *Edit book details* and access to the book, checked on each request; downloading also needs *Download files*; one worker, 20 jobs waiting, one per book, caps on length, output and stalls; duplicates reported only among books the viewer sees | Done, but see the accepted risk on space |
| A plugin reaching the host's files, credentials or database | No plugin code runs in the server or is started by it. A plugin is a service asked over HTTP and given no path, key or access to the database; see [ADR 0044](../decisions/0044-plugins.md) | Done |
| A plugin given more than it was approved for | Nothing is sent before an administrator approves the exact description shown; a closed list of permissions, checked at every request; asking for more removes the approval | Done |
| A plugin's answers used to harm the server or its users | Caps on size, time, count and requests at once; text cleaned and shown as text; covers decoded and re-encoded; content files named by the server, their first bytes checked, and no address of the plugin's choosing fetched; actions are a scan, reading podcast feeds again and a database snapshot, each approved, rate limited across restarts and audited | Done |
| A storage plugin naming files outside its folder, or sending other bytes than asked | Listed names must be valid relative keys, hidden ones are skipped, nothing is written under its names but hashed cache files; bodies are held to the length asked for and a wrong range is refused | Done |
| A storage plugin that fails making books look deleted | A failed, broken-off, endless or partly unreadable listing marks nothing missing; a file is only gone while the folder still answers; off or unapproved counts as unavailable | Done |
| A plugin used to send out the whole catalogue through bulk lookups | A separate permission, `metadata.match_many`; a run is started by an editor, over books they may see, at most 500; results are never applied without a person | Done |
| A plugin filling the disk with backups or losing the administrator's | Once a day each; kept apart by name and pruned only among themselves | Done |
| A plugin address used to reach the private network | The guarded client with its own allow list, no redirects, plain http only to listed addresses | Done |
| Forged or replayed request to a plugin | HMAC-SHA-256 over time and body; the plugin has to check it | Done, plugin's part |
| A failing or slow plugin holding up the server | Events are queued and never waited for; bounded queues; four requests at once; left alone after repeated failures | Done |
| Plugin addresses, secrets and settings read from a copy of the database | Sealed with `secrets.key`, bound to the plugin; secret settings are never returned | Done |
| Management of a hosted server by someone else | Off without a token of 32 characters or more, compared in constant time; accounts, sessions and API keys don't open it; refusals are logged and actions audited; the hosting proxy refuses `/management` from outside; see [ADR 0043](../decisions/0043-hosting-management.md) | Done |
| A customer lifting their own limits | No route but the management API changes them; counted inside the creating transaction for accounts and libraries; a route that sends files is limited unless known not to | Done, see accepted risk on exactness |
| One customer of a host reaching another's data | A server, database, keys, volumes and network each; no shared database | Done |
| A hostile logo or colour from the host | The logo is decoded and written again as PNG; colour and address are checked; names are shown as text | Done |

## With PostgreSQL

| Threat | Protection | Status |
| --- | --- | --- |
| The database password read from a log or an error | The address is read from the environment, hidden in help output, and left out of messages about it | Done |
| Limits and one-use codes passed by writers running at once | Every write takes one advisory lock, across processes, before it reads what it decides on; readers' connections cannot write; see [ADR 0045](../decisions/0045-postgresql.md) | Done |
| Text a person typed changing a statement | The same bound parameters on both engines; words searched for are split to letters and digits before they become a query | Done |
| The database reached or watched across a network | The Compose setup does not publish it; TLS is required only if the address says `sslmode` | Operator's choice |

## With streaming nodes

Nodes are only there when `SHELFPHONIC_NODES` is set. A node is treated as a machine that may be
stolen or taken over.

| Threat | Control |
| --- | --- |
| A stolen node acting as the server or as people | It holds no database, password, session or server key; only its token, its own signing keys and the media mounted on it |
| Guessing or changing a media address | A keyed MAC over node, grant, file and expiry; one file, short-lived, and checked against what the server remembers granting |
| A leaked media address | It works until it expires or the sign-in, account, access or limit behind it ends, which the server checks while bytes flow; keys can be replaced at once |
| One node making addresses for another | Each node has its own key |
| Sign-in cookies or headers reaching a node | No redirect to a node on the server's host name, none for a request with `Authorization` |
| The node API from outside | 404 unless configured; a token per node, compared in constant time |
| A node that can't reach the server | It stops sending after ten seconds |
| A node overstating what it sent | Capped at the size of the file for each transfer |

What a node can still do: read and pass on any file mounted on it, see the addresses and times
of the requests it serves, report less than it sent (so limits and statistics undercount), or
keep sending after being told to stop. Run nodes only on machines you would trust with a copy
of the media, and remove one that is lost from the file, then restart.

The server compares the node's host name with the one a request arrived under. A reverse proxy
that replaces `Host` hides it: set `SHELFPHONIC_PUBLIC_URL`, and never give a node the server's
own host name, or browsers will send it their cookies. The web client's content security policy
also allows the nodes' origins.

## With the mobile app

| Threat | Control |
| --- | --- |
| A password or token read on the network | HTTPS required; plain HTTP only to a home network address, after a warning |
| Another machine at the same home address, on another network, collecting the token | Without HTTPS the server must answer a challenge with a key given at sign-in before any token is sent |
| A forged "signed out" over plain HTTP, leaving the token usable and unrevoked | A 401 without HTTPS ends nothing; a sign-out is queued before it is tried and sent only to the proven server |
| The token sent to another host | No redirect is followed |
| The token read from the phone or a backup of it | Kept in the Keychain or Keystore-encrypted storage, bound to the device; nothing is backed up or moved to a new Android phone |
| Another app reading audio through the player's local address | It listens on loopback under a random 256-bit path, and passes on only audio streams |
| A hostile server writing files where it likes | Identifiers that become file names are checked |
| A lost phone | End its sign-in under your account's devices. Downloaded files stay on it, and are only as safe as the phone's lock |

## Accepted risks

- The mobile app over plain HTTP, on a home network only and after a warning, can be read and
  changed by others on that network. The server check does not help against someone who saw the
  sign-in, or who relays the challenge to the real server, or a network change between the check
  and the next request. Use HTTPS.
- With PostgreSQL, whoever reaches the database with its password, or reads its disk or dumps,
  has what a copy of the SQLite file would give. Secrets sealed with `secrets.key` stay sealed.
- Whoever hosts a server can read all of it: the management token fetches the database, and the
  host holds the disks. The hosting inventory holds every instance's token, so whoever reads it
  controls every customer. The controller API's token does the same, short of reading data.
- The hosting tool reaches instances over plain HTTP and expects a private network.
- A storage limit can be passed by work that runs at the same time, and restoring an older
  database brings back its limits and suspension.
- Any client can fill the list of failed requests and push older ones out. The server log has
  them all.
- What a client calls itself and its device is shown to administrators as it was said, and can't be
  trusted to be true.
- Whoever can read an account's mail, or what passes through the mail server, can use its reset
  link, unless two-step sign-in is on. Anyone who knows a user name can have three such mails an
  hour sent to its owner.
- Anyone allowed to download can have the server mail books to up to five addresses of their
  choosing, within the daily limit.
- Someone who may edit books can have new files made again and again. They are never removed by
  the server and there is no total limit, so the output disk, by default the one with the
  database, can fill up.
- An API key works on its own until it ends, without a second factor. Restoring an older database
  brings back keys revoked since. Removing someone only at the sign-in provider leaves theirs.
- An administrator can make the server send event names, titles and library names to any public
  address, and learns the status an allowed address answers with.
- FFmpeg and pdftoppm run as the server's user. On Linux it is shut off from other files and the network
  as far as the kernel allows: before 5.13 files are not limited, and before 6.7 the one used for
  a remote file may connect to any TCP port. On Windows and macOS a file that takes over FFmpeg
  gets what the server can get. The container's non-root user and a read-only media mount limit
  the damage.
- The PDF and picture code of pdf.js and of the browser parses hostile input. They are kept up to
  date rather than contained further. So does the browser's font code, for a font its own user
  chose to upload.
- A comic's picture is decoded by the reader's browser. A huge one can use up its memory.
- Someone who may read a book can save what the browser shows, with or without *Download files*.
  For EPUB and comic parts and podcast episodes, the permission to keep a copy is enforced by the
  web app only.
- Copies kept for offline use are not encrypted, and can be read by anyone with the browser's
  files. Without a connection, whoever opens the browser gets them: access taken away on the server
  takes effect when the device next reaches it.
- The play queue, unlike kept copies, stays in the browser's storage when a sign-in merely expires
  or another account signs in, so someone with the browser's files can read its titles.
- Without HTTPS, everything including passwords is readable on the network. The server
  does not terminate TLS; the installation guide requires a proxy for remote access.
- A proxy may log playback addresses and `?token=`. Both expire, but keep such logs private.
- Exported Markdown keeps a person's own notes as typed, so a viewer acts on any Markdown in them.
- Highlights and notes are not encrypted in the database, its backups or a kept copy.
- Changes to them that wait to be sent stay in the browser's storage, also after signing out, so
  someone with the browser's files can read their text.
- The limit on conversions is shared by everyone. One person can use all of it, and others then
  have to wait for a file their browser can't play.
- Whoever manages podcasts can make the server fetch any public address, and any address on the
  podcast allow list, and learns from the error whether it answered.
- Feed addresses, which may hold a secret, are stored in the database unencrypted and are in
  backups and OPML exports.
- Reading apps send their app password with every request, readable on the network without HTTPS.
- Someone who knows a username can, with 200 wrong passwords, stop that person signing in for ten
  minutes. Reading apps with the right app password keep working.
- Rate-limit counters live in memory and reset on restart. The lock on wrong codes does not.
- Someone who has an account's password can keep its authenticator codes locked. The owner
  signs in with a recovery code and changes the password.
- Time-based codes can be phished: a fake page that passes a code on at once gets in. Passkeys
  can't.
- Whoever controls the sign-in provider, or an account there, controls the linked account here
  (unless it has two-step sign-in). With account creation on, they can also make new accounts.
- Removing someone at the provider does not end their sessions here.
- The administrator can point the server at any public address as the provider, and learns from
  the error whether it answered.
- An administrator can reset anyone else's second step, and can already set their password.

- A plugin sees what its permissions cover and can send it anywhere. Approving one is trusting its
  author and whoever runs it. The server does not isolate the plugin's own process: run it as
  another user or in a container without the data and media folders.
- Books from a content plugin join a library and are parsed like any other file, as are files on a
  storage plugin, which can also change a file between two reads or report one as gone.
- Events waiting for a plugin are stored in the database as they will be sent (titles and authors,
  never who asked) until delivered or a day old.
- What a plugin says when it fails is shown to whoever asked, so it could mislead them.
