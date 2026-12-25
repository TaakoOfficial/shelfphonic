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
      canDownload = json['can_download'] as bool;
  final String id;
  final String username;
  final bool canDownload;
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

class WorkSummary {
  WorkSummary.fromJson(Json json)
    : id = safeId(json['id']),
      title = json['title'] as String,
      subtitle = json['subtitle'] as String?,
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

  List<Edition> get playable => [
    for (final edition in editions)
      if (edition.playable) edition,
  ];
}
