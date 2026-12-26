# Audiobookshelf compatibility

**Status: experimental.** The server side is written and tested. One client library has passed.
**No phone app has been tested yet**, so Shelfphonic does not claim to work with any.

Podcasts, converted audio, smart collections and reading places have server tests but still
need testing with a client library or app. For reading places, we also compared requests
and responses with a local Audiobookshelf 3.0.1 server.

| Application | Version | Sign in | Browse | Stream | Offline | Progress sync | Limitations |
|---|---|---|---|---|---|---|---|
| [aioaudiobookshelf](https://pypi.org/project/aioaudiobookshelf/), the library behind Music Assistant | 0.2.2 | Yes | Yes | Yes, with byte ranges | Late sessions: yes. It has no downloads. | Yes, also live | Music Assistant itself was not tested. Podcast calls were not tried. |

To connect an app, enter Shelfphonic's address where it asks for the Audiobookshelf server, and
sign in with your Shelfphonic account. Outside your own network this needs HTTPS. Please report
what works and what doesn't, with the app's name and version.

**Accounts with two-step sign-in.** These apps ask only for a username and a password. Type the
password and, directly after it, the six digits from your authenticator. A password alone is
refused with a message saying so, and recovery codes are not accepted here
([ADR 0012](../decisions/0012-two-factor.md)). Whether each app shows that message has not been
tried.

`SHELFPHONIC_APP_API=false` switches the whole layer off.

## Sources

- <https://api.audiobookshelf.org/>, which describes itself as out of date.
- [Discussion 4460](https://github.com/advplyr/audiobookshelf/discussions/4460): the sign-in
  flow introduced in 2.26.0.
- Answers recorded from an Audiobookshelf 3.0.1 server and compared with Shelfphonic's for the
  same books.
- What open-source clients request and which fields they require: Lissen, the official Android
  app and aioaudiobookshelf.

The layer is written from documentation and observed behaviour, not from Audiobookshelf's source
code.

## What an app sees

- **A library item is one audiobook edition**, with the work's ebook attached. A work without
  audio appears once, as its oldest ebook. The item's id is the edition's id, so progress stays
  with one recording.
- **The version reported is 2.26.0**, the first with the sign-in flow used here. Apps switch
  features on by version. `/status` also names Shelfphonic.
- **Paths are made up from the title.** Apps need one, but not the server's real folders.
- **Editing is reported as not allowed**, even for administrators, so that apps hide controls
  that would fail. Edit books in the browser.
- **No permanent token.** Older Audiobookshelf versions gave one out. Each app here is a
  sign-in that can be ended under Settings.
- **Covers require an access token.** Send a bearer header or use `?token=` on the image
  request. Apps that request covers anonymously receive 401 and may show no artwork.
  A book outside the account's libraries returns 404, including on a cache check.

## Progress

The rules of [ADR 0006](../decisions/0006-progress.md) apply: the newest action wins. These apps
send a time from the device's clock instead of an age. A time in the future counts as now. A
device whose clock runs behind can lose to an older position.

Sending the same offline session twice changes nothing. One that can't be saved doesn't stop the
others.

## Podcasts

All podcasts form one library, **Podcasts**, which appears once there is one. Everyone signed
in sees it. Each podcast is an item and carries its episodes. Apps can browse, search by name
or author, see the newest episodes, play, keep a place for each episode, mark it played, and
send listening from a time offline. Downloading an episode into an app needs the *Download
files* permission; listening does not. Subscribing, refreshing and server downloads are done in
the browser.

## Converted audio

A file is sent as it is unless the app asks otherwise: after it failed to play
(`forceTranscode`), or because its type is not among those the app names
(`supportedMimeTypes`). Then it is sent as HLS with MP3 sound, converted as it is played. This
needs `SHELFPHONIC_MAX_TRANSCODES` above 0. A file in an S3 bucket or on a WebDAV server is first
copied to the server's cache, so the first part of each file can take a while, and one larger than
the whole cache (`SHELFPHONIC_CACHE_MB`) is not converted. An episode the server has not downloaded
is converted from the publisher's file, if the publisher's server sends parts of files and the file
is within the download size limit; otherwise it is sent as it is. An app that fetches files
itself instead of playing the session's tracks (Lissen appears to) gets the original.

## Reading places

Apps can send a reading place to `PATCH /api/me/progress/{id}` or include it in
`PATCH /api/me/progress/batch/update`. Use the library item id, even when reading the
ebook attached to an audiobook. The server keeps listening time separately.

For example, this saves page 4 of a comic.

```json
{"ebookLocation":"4","ebookProgress":0.75}
```

- PDF, CBZ and CBR use a page number starting at 1. Comic pages must be within the scanned book.
- EPUB and KEPUB use an `epubcfi(...)` location of up to 1,024 bytes. Apps get that
  location back. The browser estimates its place from the fraction of the book read. When
  the browser or KOReader saves a newer place, apps receive the fraction without a CFI.
- `ebookProgress` must be between 0 and 1. Send `lastUpdate` in Unix milliseconds for
  offline changes. Without it the server uses arrival time. An explicit timestamp must
  be newer than the saved place, even if it reports a later page.
- Send `isFinished` to change the reading status. Otherwise the book keeps its previous
  status, even on the last page. A new reading record defaults to unfinished. When the
  book also has listening progress, the combined response shows listening status.
- Send listening and reading changes separately. A reading report with a nonzero
  `currentTime` or `progress` returns 400. Resetting a combined record clears listening
  only. Clear a reading place in the browser.

The request fields were checked against a local Audiobookshelf 3.0.1 server with generated
books. No mobile reader has been verified.

## Collections and playlists

Apps can list, make, change and delete them, following what version 3.0.1 was observed to do
([ADR 0009](../decisions/0009-lists.md)). aioaudiobookshelf 0.2.2 ran its list calls against this
without a failure. No phone app has been tried.

Smart collections are listed after the collections and can't be changed from an app. At most
ten are shown, each with its first 50 books by title, and those that match nothing are left
out.

## Live updates

An open app is told, over its WebSocket, what changed in the browser or in another app:

| Change | Event | Who hears it |
|---|---|---|
| A listening or reading position, of a book or an episode | `user_item_progress_updated` | That person |
| A bookmark | `user_updated` | That person |
| A playlist | `playlist_added`, `_updated`, `_removed` | Its owner |
| A collection | `collection_added`, `_updated`, `_removed` | Everyone who sees the library |

Audiobookshelf 3.0.1 was observed to tell only one account about a collection; here everyone who
can see it hears. An import, and deleting a library or an account, send nothing.

## Not supported

| | What happens |
|---|---|
| Uploads, editing, subscribing to podcasts, server administration | 404 |
| Cover pictures chosen for a collection or playlist | Ignored |
| Podcast episodes in playlists | Refused |
| Saving a reading place in other formats, or combining it with a nonzero listening position | Refused with 400 |
| Converting book files larger than the cache | The file is sent as it is |
| Tags, publishers, decades as filters | Not offered; asking for one gives an empty list |
| Author pictures | 404 |
| Home page | Books: continue listening, recently added and listen again. Podcasts: continue listening, newest episodes and recently added |
| Live updates of books and libraries | A scan or an edit shows the next time the app asks. A proxy must allow WebSockets for the rest. |
| Reading ebooks in the official app | Untested. It may need cross-origin permission, which isn't given. |

## Testing a client

1. Make an account that isn't an administrator, with one library.
2. Sign in, browse, search, open a series and an author.
3. Play a book of several files. Seek across a file boundary. Stop, and look for the position in
   the browser.
4. Download a book. Switch the network off, listen, go back a chapter, switch it on again.
5. Leave the app for more than 15 minutes and use it again. It must not ask for the password.
6. End the sign-in under Settings in the browser. Playback must stop at the next request.
7. Open a podcast, play an episode, stop, and look for the position in the browser.
8. Play a file the device can't (Apple Lossless on Android, say). It must play and seek.
9. Read part of a PDF in the browser and open the same book in the app.
10. Search the log for "an app asked for something not supported yet".

Add the app and its exact version to the table only after all of this.
