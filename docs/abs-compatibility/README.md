# Audiobookshelf compatibility

**Status: experimental.** The server side is written and tested. One client library has passed.
**No phone app has been tested yet**, so Shelfphonic does not claim to work with any.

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

## Progress

The rules of [ADR 0006](../decisions/0006-progress.md) apply: the newest action wins. These apps
send a time from the device's clock instead of an age. A time in the future counts as now. A
device whose clock runs behind can lose to an older position.

Sending the same offline session twice changes nothing. One that can't be saved doesn't stop the
others.

## Collections and playlists

Apps can list, make, change and delete them, following what version 3.0.1 was observed to do
([ADR 0009](../decisions/0009-lists.md)). aioaudiobookshelf 0.2.2 ran its list calls against this
without a failure. No phone app has been tried.

## Live updates

An open app is told, over its WebSocket, what changed in the browser or in another app:

| Change | Event | Who hears it |
|---|---|---|
| A listening position | `user_item_progress_updated` | That person |
| A bookmark | `user_updated` | That person |
| A playlist | `playlist_added`, `_updated`, `_removed` | Its owner |
| A collection | `collection_added`, `_updated`, `_removed` | Everyone who sees the library |

Audiobookshelf 3.0.1 was observed to tell only one account about a collection; here everyone who
can see it hears. An import, and deleting a library or an account, send nothing.

## Not supported

| | What happens |
|---|---|
| Podcasts, uploads, editing, server administration | 404 |
| Cover pictures chosen for a collection or playlist | Ignored |
| Podcast episodes in playlists | Refused |
| Positions in ebooks | Refused with 400, so the app doesn't believe they were saved |
| Transcoding | Apps get files as they are. The device must be able to play them. |
| Tags, publishers, decades as filters | Not offered; asking for one gives an empty list |
| Author pictures | 404 |
| Home page | Continue listening and recently added only |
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
7. Search the log for "an app asked for something not supported yet".

Add the app and its exact version to the table only after all of this.
