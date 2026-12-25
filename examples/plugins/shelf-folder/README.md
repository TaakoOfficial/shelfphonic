# Shelf folder

A small, real plugin that works from one folder of yours. It offers the EPUB files there as a
source of books, looks up details in a `records.json` you keep, writes down what happened,
asks for a scan when its inbox changes, exports the catalogue as CSV and reads a CSV reading
list. It needs Node 22 or newer and nothing else.

```sh
mkdir -p data/books data/inbox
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

The protocol is described in [the plugin author guide](../../../docs/development/plugins.md).
