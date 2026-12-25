/// The parts of the server's answers this app reads. See web/openapi.json.
library;

typedef Json = Map<String, dynamic>;

List<T> _list<T>(Object? value, T Function(Json) read) => [
  for (final item in (value as List? ?? const [])) read(item as Json),
];

final _id = RegExp(r'^[A-Za-z0-9_-]{1,100}$');

/// An identifier that may become part of a path or a file name. A server that sends
/// anything else is refused rather than trusted with where files go.
String safeId(Object? value) {
  if (value is String && _id.hasMatch(value)) return value;
  throw const FormatException('The server sent an identifier that is not one.');
}

class Me {
  Me.fromJson(Json json)
    : id = safeId(json['id']),
      username = json['username'] as String,
      canDownload = json['can_download'] as bool,
      canEdit = json['can_edit'] == true;
  final String id;
  final String username;
  final bool canDownload;

  /// May change collections.
  final bool canEdit;
}

class Library {
  Library.fromJson(Json json) : id = safeId(json['id']), name = json['name'] as String;
  final String id;
  final String name;
}

class Progress {
  Progress.fromJson(Json json)
    : positionMs = json['position_ms'] as int,
      finished = json['finished'] as bool,
      updatedAt = json['updated_at'] as int;
  final int positionMs;
  final bool finished;

  /// When the person was there, by the server's clock.
  final int updatedAt;
}

/// A series a book is in, and its number there.
class SeriesPlace {
  SeriesPlace(this.id, this.name, this.sequence);
  final String id;
  final String name;
  final String? sequence;
}

class WorkSummary {
  WorkSummary.fromJson(Json json)
    : id = safeId(json['id']),
      title = json['title'] as String,
      subtitle = json['subtitle'] as String?,
      libraryId = json['library_id'] == null ? null : safeId(json['library_id']),
      seriesPlaces = _list(
        json['series'],
        (s) => SeriesPlace(safeId(s['id'] ?? 'unknown'), s['name'] as String, s['sequence'] as String?),
      ),
      authors = _list(json['authors'], (a) => a['name'] as String),
      series = _list(json['series'], (s) {
        final sequence = s['sequence'] as String?;
        return sequence == null ? s['name'] as String : '${s['name']} #$sequence';
      }),
      kinds = [for (final kind in json['kinds'] as List) kind as String],
      coverVersion = (json['cover'] as Json?)?['version'] as String?,
      progressEditionId = (json['progress'] as Json?)?['edition_id'] as String?;
  final String id;
  final String title;
  final String? subtitle;
  final String? libraryId;
  final List<SeriesPlace> seriesPlaces;
  final List<String> authors;
  final List<String> series;
  final List<String> kinds;

  /// Null for a book without a cover.
  final String? coverVersion;

  /// The recording or ebook the person was last in.
  final String? progressEditionId;

  bool get isAudiobook => kinds.contains('audiobook');
}

class WorkPage {
  WorkPage.fromJson(Json json)
    : items = _list(json['items'], WorkSummary.fromJson),
      total = json['total'] as int,
      page = json['page'] as int;
  final List<WorkSummary> items;
  final int total;
  final int page;
}

class MediaFile {
  MediaFile.fromJson(Json json)
    : id = safeId(json['id']),
      name = json['name'] as String,
      format = json['format'] as String,
      size = json['size'] as int,
      durationMs = json['duration_ms'] as int?;
  final String id;
  final String name;
  final String format;
  final int size;
  final int? durationMs;
}

class Chapter {
  Chapter.fromJson(Json json) : startMs = json['start_ms'] as int, title = json['title'] as String;
  Chapter(this.startMs, this.title);

  /// In the whole recording.
  final int startMs;
  final String title;
}

class Edition {
  Edition.fromJson(Json json)
    : id = safeId(json['id']),
      kind = json['kind'] as String,
      present = json['status'] == 'present',
      narrators = _list(json['narrators'], (n) => n['name'] as String),
      files = _list(json['files'], MediaFile.fromJson),
      chapters = _list(json['chapters'], Chapter.fromJson);
  final String id;
  final String kind;
  final bool present;
  final List<String> narrators;
  final List<MediaFile> files;
  final List<Chapter> chapters;

  /// The files that can be played, in order. One whose length is unknown is left out, as
  /// the web player does.
  List<MediaFile> get tracks => [
    for (final file in files)
      if ((file.durationMs ?? 0) > 0) file,
  ];

  int get durationMs => tracks.fold(0, (sum, file) => sum + file.durationMs!);

  bool get playable => kind == 'audiobook' && present && tracks.isNotEmpty;

  /// An ebook the server can be asked to open.
  bool get readable => kind == 'ebook' && present && files.isNotEmpty;
}

class Bookmark {
  Bookmark.fromJson(Json json) : seconds = json['seconds'] as int, title = json['title'] as String;

  /// From the start of the recording. There is at most one to each second.
  final int seconds;
  final String title;
}

/// A collection, which everyone with the library sees, or a playlist, which is its owner's.
class BookList {
  BookList.fromJson(Json json)
    : id = safeId(json['id']),
      libraryId = safeId(json['library_id']),
      collection = json['kind'] == 'collection',
      name = json['name'] as String,
      description = json['description'] as String?,
      editionIds = [for (final id in json['edition_ids'] as List) safeId(id)],
      entries = _list(json['entries'], ListEntry.fromJson);
  final String id;
  final String libraryId;
  final bool collection;
  final String name;
  final String? description;
  final List<String> editionIds;

  /// Only when one list is asked for.
  final List<ListEntry> entries;
}

class ListEntry {
  ListEntry.fromJson(Json json)
    : editionId = safeId(json['edition_id']),
      work = WorkSummary.fromJson(json['work'] as Json),
      available = (json['work'] as Json)['available'] != false;
  final String editionId;
  final WorkSummary work;
  final bool available;

  bool get playable => available && work.isAudiobook;
}

class Podcast {
  Podcast.fromJson(Json json)
    : id = safeId(json['id']),
      title = json['title'] as String,
      author = json['author'] as String? ?? '',
      episodeCount = json['episode_count'] as int,
      coverVersion = (json['cover'] as Json?)?['version'] as String?;
  final String id;
  final String title;
  final String author;
  final int episodeCount;
  final String? coverVersion;
}

class Episode {
  Episode.fromJson(Json json)
    : id = safeId(json['id']),
      podcastId = safeId(json['podcast_id']),
      title = json['title'] as String,
      audioType = json['audio_type'] as String,
      durationMs = json['duration_ms'] as int?,
      publishedAt = json['published_at'] as int,
      size = json['size'] as int?,
      keptOnServer = json['download'] == 'done',
      progress = json['progress'] == null ? null : Progress.fromJson(json['progress'] as Json);
  final String id;
  final String podcastId;
  final String title;

  /// Such as `audio/mpeg`, or `video/mp4` for one that is only video.
  final String audioType;

  /// What the feed says, which is often wrong.
  final int? durationMs;

  /// Milliseconds since 1970, or 0 if the feed does not say.
  final int publishedAt;
  final int? size;

  /// The server holds its own copy, which it can convert.
  final bool keptOnServer;
  final Progress? progress;

  bool get isVideo => audioType.startsWith('video/');

  /// The file ending this is, as an audiobook's format is named.
  String get format => switch (audioType) {
    'audio/mpeg' => 'mp3',
    'audio/mp4' => 'm4a',
    'video/mp4' => 'mp4',
    'video/webm' => 'webm',
    _ => audioType.split('/').last,
  };
}

/// One episode with its notes. [json] is kept to be stored with a download.
class EpisodeDetail {
  EpisodeDetail.fromJson(this.json)
    : episode = Episode.fromJson(json['episode'] as Json),
      podcastTitle = json['podcast_title'] as String,
      coverVersion = (json['cover'] as Json?)?['version'] as String?,
      notes = [
        for (final block in json['notes'] as List? ?? const [])
          (
            kind: (block as Json)['kind'] as String,
            text: [for (final run in block['runs'] as List) (run as Json)['text'] as String].join(),
          ),
      ];
  final Json json;
  final Episode episode;
  final String podcastTitle;
  final String? coverVersion;

  /// Show notes as plain text. Links in them are not followed.
  final List<({String kind, String text})> notes;
}

class PodcastDetail {
  PodcastDetail.fromJson(Json json)
    : podcast = Podcast.fromJson(json['podcast'] as Json),
      episodes = _list(json['episodes'], Episode.fromJson),
      more = json['more'] as bool;
  final Podcast podcast;
  final List<Episode> episodes;
  final bool more;
}

/// One book with its recordings. [json] is kept to be stored with a download.
class WorkDetail {
  WorkDetail.fromJson(this.json)
    : summary = WorkSummary.fromJson(json),
      description = json['description'] as String?,
      editions = _list(json['editions'], Edition.fromJson);
  final Json json;
  final WorkSummary summary;
  final String? description;
  final List<Edition> editions;

  String get id => summary.id;

  List<Edition> get readable => [
    for (final edition in editions)
      if (edition.readable) edition,
  ];

  List<Edition> get playable => [
    for (final edition in editions)
      if (edition.playable) edition,
  ];
}
