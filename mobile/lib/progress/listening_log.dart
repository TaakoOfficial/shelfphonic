/// Time spent listening, for the server's history and statistics. Counted by the clock, so
/// half an hour at double speed is half an hour.
///
/// Each unbroken stretch has an identifier chosen here and is sent with its totals so far, so
/// sending it again changes nothing. Stretches are kept on the phone until the server has
/// them, and say how long ago they happened, so that one heard offline lands on its own day.
library;

import 'dart:math';

import '../api/client.dart';
import '../api/errors.dart';
import '../data/json_file.dart';

/// A break this long ends one entry in the history and begins another.
const _newStretchAfter = Duration(minutes: 10);

/// The most one tick may add. A longer gap means the phone slept, not that someone listened.
const _mostPerTick = Duration(seconds: 5);

/// The server's codes for a report it will never take.
const _refusedForGood = {'edition_not_found', 'not_an_audiobook', 'episode_not_found', 'invalid_session'};

/// A random UUID, version 4.
String newId() {
  final random = Random.secure();
  final bytes = [for (var i = 0; i < 16; i++) random.nextInt(256)];
  bytes[6] = (bytes[6] & 0x0f) | 0x40;
  bytes[8] = (bytes[8] & 0x3f) | 0x80;
  final hex = [for (final byte in bytes) byte.toRadixString(16).padLeft(2, '0')].join();
  return '${hex.substring(0, 8)}-${hex.substring(8, 12)}-${hex.substring(12, 16)}-'
      '${hex.substring(16, 20)}-${hex.substring(20)}';
}

/// The listener's calendar day.
String localDay(DateTime time) {
  String two(int n) => '$n'.padLeft(2, '0');
  return '${time.year}-${two(time.month)}-${two(time.day)}';
}

class _Stretch {
  _Stretch(this.of, this.episode, this.day, this.startMs, this.beganAt) : id = newId();
  final String id;
  final String of;
  final bool episode;
  final String day;
  final int startMs;
  final int beganAt;
  int positionMs = 0;
  int listenedMs = 0;
  int at = 0;

  Map<String, dynamic> toJson() => {
    'of': of,
    'episode': episode,
    'day': day,
    'start_ms': startMs,
    'position_ms': positionMs,
    'listened_ms': listenedMs,
    'began_at': beganAt,
    'at': at,
  };
}

class ListeningLog {
  ListeningLog({required this.api, required this._file, DateTime Function()? now})
    : _now = now ?? DateTime.now;

  final ApiClient api;
  final JsonFile _file;
  final DateTime Function() _now;
  Future<void>? _flushing;
  _Stretch? _stretch;

  /// When time was last counted. Null while nothing is heard.
  DateTime? _countedAt;

  int get pendingCount => _file.read().length;

  /// Sound has started.
  void start() => _countedAt = _now();

  /// The sound has stopped, or is about to be somewhere else.
  void stop() => _countedAt = null;

  /// Adds the time since the last count, while [id] is heard at [positionMs].
  void count(String id, {required bool episode, required int positionMs}) {
    final now = _now();
    final last = _countedAt;
    _countedAt = now;
    if (last == null) return;
    var spent = now.difference(last);
    if (spent > _mostPerTick) spent = _mostPerTick;
    if (spent <= Duration.zero) return;
    final day = localDay(now);
    var stretch = _stretch;
    if (stretch == null ||
        stretch.of != id ||
        stretch.day != day ||
        now.millisecondsSinceEpoch - stretch.at > _newStretchAfter.inMilliseconds) {
      // What the last one had is kept before it is let go.
      _keep();
      stretch = _stretch = _Stretch(
        id,
        episode,
        day,
        positionMs,
        now.millisecondsSinceEpoch - spent.inMilliseconds,
      );
    }
    stretch.listenedMs += spent.inMilliseconds;
    stretch.positionMs = positionMs;
    stretch.at = now.millisecondsSinceEpoch;
  }

  /// Under a second isn't worth an entry.
  void _keep() {
    final stretch = _stretch;
    if (stretch == null || stretch.listenedMs < 1000) return;
    final all = _file.read();
    all[stretch.id] = stretch.toJson();
    _file.write(all);
  }

  /// Keeps what has been counted and tries to send it.
  Future<void> save() {
    _keep();
    return flush();
  }

  /// Sends what is waiting, one at a time. What can't be sent now stays.
  Future<void> flush() => _flushing ??= _flush().whenComplete(() => _flushing = null);

  Future<void> _flush() async {
    for (final id in _file.read().keys.toList()) {
      final entry = _file.read()[id] as Map<String, dynamic>?;
      if (entry == null) continue;
      final episode = entry['episode'] as bool;
      final now = _now().millisecondsSinceEpoch;
      // A clock that went back gives no age; the server takes it for now.
      int age(Object? at) => max(0, now - (at as int));
      try {
        await api.put(episode ? '/podcast-listening/$id' : '/listening/$id', {
          episode ? 'episode_id' : 'edition_id': entry['of'],
          'day': entry['day'],
          'start_ms': entry['start_ms'],
          'position_ms': entry['position_ms'],
          'listened_ms': entry['listened_ms'],
          'began_age_ms': age(entry['began_at']),
          'age_ms': age(entry['at']),
        });
      } on SessionEnded {
        return;
      } on ApiException catch (error) {
        if (!_refusedForGood.contains(error.code)) continue;
      } on Unreachable {
        return;
      }
      // More may have been heard while this was on its way.
      final all = _file.read();
      final since = all[id] as Map<String, dynamic>?;
      if (since != null && since['listened_ms'] == entry['listened_ms'] && since['at'] == entry['at']) {
        all.remove(id);
        _file.write(all);
      }
    }
  }
}
