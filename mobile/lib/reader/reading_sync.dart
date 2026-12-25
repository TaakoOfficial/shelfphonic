/// How far the listener has read, kept on the phone until the server has it. The same rules
/// as for listening places: the newest one wins, told by how long ago it was.
library;

import '../api/client.dart';
import '../api/errors.dart';
import '../data/json_file.dart';

/// Sent for a place from before the phone's clock was set back.
const _unknownAge = 365 * 24 * 60 * 60 * 1000;

const _refusedForGood = {'edition_not_found', 'not_an_ebook', 'invalid_progress'};

class ReadingPlace {
  ReadingPlace({
    required this.location,
    required this.fraction,
    required this.finished,
    required this.readAt,
    this.pending = false,
  });
  ReadingPlace.fromJson(Map<String, dynamic> json)
    : location = json['location'] as String,
      fraction = (json['fraction'] as num).toDouble(),
      finished = json['finished'] as bool? ?? false,
      readAt = json['read_at'] as int? ?? 0,
      pending = json['pending'] as bool? ?? false;

  final String location;
  final double fraction;
  final bool finished;

  /// By the phone's clock.
  final int readAt;

  /// Not yet sent.
  final bool pending;

  Map<String, dynamic> toJson() => {
    'location': location,
    'fraction': fraction,
    'finished': finished,
    'read_at': readAt,
    'pending': pending,
  };
}

class ReadingSync {
  ReadingSync({required this.api, required this._file, DateTime Function()? now})
    : _now = now ?? DateTime.now;

  final ApiClient api;
  final JsonFile _file;
  final DateTime Function() _now;
  Future<void>? _flushing;

  ReadingPlace? local(String editionId) {
    final entry = _file.read()[editionId] as Map<String, dynamic>?;
    return entry == null ? null : ReadingPlace.fromJson(entry);
  }

  int get pendingCount => _file.read().values.where((e) => (e as Map)['pending'] == true).length;

  void _put(String editionId, ReadingPlace? place) {
    final all = _file.read();
    if (place == null) {
      all.remove(editionId);
    } else {
      all[editionId] = place.toJson();
    }
    _file.write(all);
  }

  /// Keeps a place and tries to send it.
  Future<void> record(String editionId, String location, double fraction) {
    _put(
      editionId,
      ReadingPlace(
        location: location,
        fraction: fraction,
        finished: false,
        readAt: _now().millisecondsSinceEpoch,
        pending: true,
      ),
    );
    return flush();
  }

  /// Sends what is waiting. What can't be sent now stays.
  Future<void> flush() => _flushing ??= _flush().whenComplete(() => _flushing = null);

  Future<void> _flush() async {
    // Each entry once, so that a report refused for now is left for the next attempt.
    final tried = <String, int>{};
    while (true) {
      String? id;
      ReadingPlace? place;
      for (final entry in _file.read().entries) {
        final found = ReadingPlace.fromJson(entry.value as Map<String, dynamic>);
        if (found.pending && tried[entry.key] != found.readAt) {
          (id, place) = (entry.key, found);
          break;
        }
      }
      if (id == null || place == null) return;
      tried[id] = place.readAt;
      final age = _now().millisecondsSinceEpoch - place.readAt;
      Map<String, dynamic>? held;
      try {
        held = await api.put('/editions/$id/reading', {
          'location': place.location,
          'fraction': place.fraction,
          'age_ms': age < 0 ? _unknownAge : age,
        }) as Map<String, dynamic>;
      } on SessionEnded {
        return;
      } on ApiException catch (error) {
        if (!_refusedForGood.contains(error.code)) continue;
      } on Unreachable {
        return;
      }
      // Something newer may have been kept while this was on its way.
      if (local(id)?.readAt != place.readAt) continue;
      _put(id, held == null ? null : ReadingPlace.fromJson({...held, 'read_at': place.readAt}));
    }
  }

  /// The newest place known: the server's if it can be asked and nothing here is waiting to
  /// be sent, and otherwise the one on this phone.
  Future<ReadingPlace?> latest(String editionId) async {
    await flush();
    final kept = local(editionId);
    if (kept != null && kept.pending) return kept;
    try {
      final answer = await api.get('/editions/$editionId/reading') as Map<String, dynamic>?;
      final since = local(editionId);
      if (since != null && since.pending) return since;
      final place = answer == null
          ? null
          : ReadingPlace.fromJson({...answer, 'read_at': _now().millisecondsSinceEpoch});
      _put(editionId, place);
      return place;
    } on ApiException {
      return kept;
    } on Unreachable {
      return kept;
    }
  }
}
