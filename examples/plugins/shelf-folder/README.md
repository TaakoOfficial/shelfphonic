# Shelf folder

A small, real plugin that works from one folder of yours. It offers the EPUB files there as a
source of books, lets a library read audiobooks and ebooks out of it, looks up details in a
`records.json` you keep (for one book or many), writes down what happened, asks for a scan
when its inbox changes, exports the catalogue as CSV and reads a CSV reading list. It needs
Node 22 or newer and nothing else.

```sh
mkdir -p data/books data/inbox data/shelf
PLUGIN_DATA=data node plugin.mjs            # listens on 127.0.0.1:9191
```

1. Start Shelfphonic with `SHELFPHONIC_PLUGIN_ALLOW=127.0.0.1`.
2. Under **Settings, Plugins**, add `http://127.0.0.1:9191`, read what it asks for and approve.
3. Put the secret that is shown in `data/secret`, then choose **Send test**.

`records.json` is a list such as:

```json
[{ "id": "emma", "title": "Emma", "authors": ["Jane Austen"], "published_year": 1815,
   "genres": ["Romance"], "description": "…", "cover": "emma.jpg" }]
```

**As storage.** Put books under `data/shelf`, laid out as in any library folder, then under
**Settings, Libraries** add a library **From a storage plugin** and name a folder inside
`shelf`, or leave it empty for all of it. Scan it. Hidden files and links are not served.
`PLUGIN_PAGE` sets how many files one page of a listing holds (500).

**More actions.** With the settings for it on, a change in `data/inbox` also has the podcast
feeds read again and the database backed up. The server limits how often each happens.

The protocol is described in [the plugin author guide](../../../docs/development/plugins.md).
