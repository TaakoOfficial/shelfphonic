# 0007: A separate layer speaks Audiobookshelf's protocol

**Decision.** `abs` is a module beside `api`. It translates requests and answers, and calls the
same functions as the native API for signing in, permissions, the catalogue, progress and files.
The native API stays free of its shapes.

**Playback addresses.** Players in these apps fetch audio without a header or a cookie. Starting
to play creates a session with 122 random bits as its id, and its address opens that book's audio
and nothing else. Every request checks that the sign-in behind it is still active and may still see
the library. It ends when the app closes it, or after 24 hours without use. The log leaves the id
out.

**Tokens in addresses.** Some apps put the access token in `?token=`. That is accepted only for
files and covers, never for data or changes. The token lasts 15 minutes and Shelfphonic doesn't log
query strings. A proxy in front may.

**Covers require sign-in.** A cover can reveal a title or a subscription. The server checks
the access token and current library permissions before returning an image or validating
a cached copy. Apps that request images anonymously may show a blank cover.

**Unknown things are refused, not ignored.** An app that is told "saved" will throw its own copy
away.

**Live updates** use a small part of Socket.IO, written here. The full protocol has features
no client needs from us.

**Consequences.** An app can depend on fields nobody documented. Only testing with that app and
version finds them, which is why the compatibility table lists only what was tested.
