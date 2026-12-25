/// Listening positions, kept on the phone until the server has them. The server decides
/// which of two is newer (docs/decisions/0006-progress.md): a report says how long ago the
/// position was heard, so that one kept while offline can't replace anything newer.
library;

import '../api/client.dart';
import '../api/errors.dart';
import '../api/models.dart';
import '../data/json_file.dart';

/// Sent in place of an age that can't be known because the phone's clock went back. Older
/// than anything, so that it never replaces a position the server has.
const _unknownAge = 10 * 365 * 24 * 60 * 60 * 1000;

/// The server's codes for a report it will never take. A 403 or 404 without one of these is
/// from something in between, such as a proxy or a firewall.
const _refusedForGood = {'edition_not_found', 'not_an_audiobook', 'episode_not_found', 'invalid_progress'};

/// What a place in an episode is kept under, apart from those in books.
String episodeKey(String episodeId) => 'episode:$episodeId';

String _path(String key) => key.startsWith('episode:')
    ? '/episodes/${key.substring('episode:'.length)}/progress'
    : '/editions/$key/progress';

class Place {
  Place({
    required this.positionMs,
    this.finished,
    required this.heardAt,
    this.serverAt,
    this.pending = false,
    this.durationMs,
  });

  Place.fromJson(Map<String, dynamic> json)
    : positionMs = json['position_ms'] as int,
      finished = json['finished'] as bool?,
      heardAt = json['heard_at'] as int,
      serverAt = json['server_at'] as int?,
      pending = json['pending'] as bool,
      durationMs = json['duration_ms'] as int?;

  final int positionMs;

  /// Null lets the server decide, as when the position was merely reached.
  final bool? finished;

  /// By the phone's clock.
  final int heardAt;

  /// By the server's clock, for a position the server has confirmed.
  final int? serverAt;

  /// Not yet sent.
  final bool pending;

  /// The length of an episode as the player here measured it.
  final int? durationMs;

  Map<String, dynamic> toJson() => {
    'position_ms': positionMs,
    'finished': finished,
    'heard_at': heardAt,
    'server_at': serverAt,
    'pending': pending,
    'duration_ms': durationMs,
  };
}

class ProgressSync {
  ProgressSync({required this.api, required this._file, DateTime Function()? now})
    : _now = now ?? DateTime.now;

  final ApiClient api;
  final JsonFile _file;
  final DateTime Function() _now;
  Future<void>? _flushing;

  Place? local(String editionId) {
    final entry = _file.read()[editionId] as Map<String, dynamic>?;
    return entry == null ? null : Place.fromJson(entry);
  }

  int get pendingCount => _file.read().values.where((e) => (e as Map)['pending'] == true).length;

  void _put(String editionId, Place? place) {
    final all = _file.read();
    if (place == null) {
      all.remove(editionId);
    } else {
      all[editionId] = place.toJson();
    }
    _file.write(all);
  }

  /// Keeps a position and tries to send it.
  Future<void> record(String editionId, int positionMs, {bool? finished, int? durationMs}) {
    _put(
      editionId,
      Place(
        positionMs: positionMs,
        finished: finished,
        heardAt: _now().millisecondsSinceEpoch,
        pending: true,
        durationMs: durationMs,
      ),
    );
    return flush();
  }

  /// Sends what is waiting, one at a time. What can't be sent now stays.
  Future<void> flush() => _flushing ??= _flush().whenComplete(() => _flushing = null);

  Future<void> _flush() async {
    // Each entry once, so that a report refused for now is left for the next attempt.
    final tried = <String, int>{};
    while (true) {
      String? id;
      Place? place;
      for (final entry in _file.read().entries) {
        final found = Place.fromJson(entry.value as Map<String, dynamic>);
        if (found.pending && tried[entry.key] != found.heardAt) {
          (id, place) = (entry.key, found);
          break;
        }
      }
      if (id == null || place == null) return;
      tried[id] = place.heardAt;
      final age = _now().millisecondsSinceEpoch - place.heardAt;
      Progress? held;
      try {
        final answer = await api.put(_path(id), {
          'position_ms': place.positionMs,
          'finished': ?place.finished,
          'duration_ms': ?place.durationMs,
          'age_ms': age < 0 ? _unknownAge : age,
        });
        held = Progress.fromJson(answer as Map<String, dynamic>);
      } on SessionEnded {
        return;
      } on ApiException catch (error) {
        // Gone or refused for good: forget it. Anything else is tried again later.
        if (!_refusedForGood.contains(error.code)) continue;
      } on Unreachable {
        return;
      }
      // Something newer may have been kept while this was on its way.
      if (local(id)?.heardAt != place.heardAt) continue;
      _put(id, held == null ? null : _confirmed(held, place.heardAt));
    }
  }

  Place _confirmed(Progress held, int heardAt) =>
      Place(positionMs: held.positionMs, finished: held.finished, heardAt: heardAt, serverAt: held.updatedAt);

  /// The newest position known for a recording: the server's if it can be asked and
  /// nothing here is waiting to be sent, and otherwise the one on this phone.
  Future<Place?> latest(String editionId) async {
    await flush();
    final kept = local(editionId);
    if (kept != null && kept.pending) return kept;
    try {
      final answer = await api.get(_path(editionId));
      // It may have been listened to while the server was being asked.
      final since = local(editionId);
      if (since != null && since.pending) return since;
      if (answer == null) {
        _put(editionId, null);
        return null;
      }
      final place = _confirmed(
        Progress.fromJson(answer as Map<String, dynamic>),
        _now().millisecondsSinceEpoch,
      );
      _put(editionId, place);
      return place;
    } on ApiException {
      return kept;
    } on Unreachable {
      return kept;
    }
  }
}
