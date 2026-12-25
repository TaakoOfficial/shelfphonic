/// What the listener has lined up to play next. Kept on the phone for one account, so it
/// needs no connection.
library;

import 'package:flutter/foundation.dart';

import '../data/json_file.dart';

/// As many as the web player takes.
const mostQueued = 200;

class QueueItem {
  QueueItem({
    required this.episode,
    required this.id,
    required this.page,
    required this.title,
    required this.by,
  });
  QueueItem.fromJson(Map<String, dynamic> json)
    : episode = json['episode'] as bool,
      id = json['id'] as String,
      page = json['page'] as String,
      title = json['title'] as String,
      by = json['by'] as String;

  final bool episode;

  /// The edition or episode.
  final String id;

  /// The book or podcast it belongs to.
  final String page;
  final String title;
  final String by;

  Map<String, dynamic> toJson() => {'episode': episode, 'id': id, 'page': page, 'title': title, 'by': by};
}

class PlayQueue extends ChangeNotifier {
  PlayQueue(this._file);
  final JsonFile _file;

  List<QueueItem> get items {
    try {
      return [
        for (final item in _file.read()['items'] as List? ?? const [])
          QueueItem.fromJson(item as Map<String, dynamic>),
      ];
    } on TypeError {
      return [];
    }
  }

  bool has(String id) => items.any((item) => item.id == id);

  void _write(List<QueueItem> items) {
    _file.write({
      'items': [for (final item in items) item.toJson()],
    });
    notifyListeners();
  }

  /// At the end. False if the queue is full. Something already in it stays where it is.
  bool add(QueueItem item) {
    final all = items;
    if (all.any((other) => other.id == item.id)) return true;
    if (all.length >= mostQueued) return false;
    _write([...all, item]);
    return true;
  }

  void remove(String id) {
    final all = items;
    final rest = [
      for (final item in all)
        if (item.id != id) item,
    ];
    if (rest.length != all.length) _write(rest);
  }

  /// One place earlier (-1) or later (1).
  void move(String id, int by) {
    final all = items;
    final from = all.indexWhere((item) => item.id == id);
    final to = from + by;
    if (from < 0 || to < 0 || to >= all.length) return;
    all.insert(to, all.removeAt(from));
    _write(all);
  }

  void clear() => _write(const []);
}
