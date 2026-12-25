/// How far the listener has read, kept on the phone until the server has it. The same rules
/// as for listening places: the newest one wins, told by how long ago it was.
library;

import 'dart:async';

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
    this.unsure = false,
    this.base,
    this.theirs,
  });
  ReadingPlace.fromJson(Map<String, dynamic> json)
    : location = json['location'] as String,
      fraction = (json['fraction'] as num).toDouble(),
      finished = json['finished'] as bool? ?? false,
      readAt = json['read_at'] as int? ?? 0,
      pending = json['pending'] as bool? ?? false,
      unsure = json['unsure'] as bool? ?? false,
      base = json.containsKey('base')
          ? json['base'] as String?
          : json['pending'] == true
          ? null
          : json['location'] as String,
      theirs = json['theirs'] == null ? null : ReadingPlace.fromJson(json['theirs'] as Map<String, dynamic>);

  final String location;
  final double fraction;
  final bool finished;

  /// By the phone's clock.
  final int readAt;

  /// Not yet sent.
  final bool pending;

  /// Read on from a place that may not have been the server's, so it is not sent over one
  /// that has moved since [base].
  final bool unsure;

  /// Where the server was last known to be.
  final String? base;

  /// Where the server is instead, for the person to choose between.
  final ReadingPlace? theirs;

  Map<String, dynamic> toJson() => {
    'location': location,
    'fraction': fraction,
    'finished': finished,
    'read_at': readAt,
    'pending': pending,
    'unsure': unsure,
    'base': base,
    'theirs': ?theirs?.toJson(),
  };
}

class ReadingSync {
  ReadingSync({required this.api, required this._file, DateTime Function()? now})
    : _now = now ?? DateTime.now;

  final ApiClient api;
  final JsonFile _file;
  final DateTime Function() _now;
  Future<void>? _flushing;

  /// Books now open without the server's place having been had, with where it was last
  /// known to be.
  final _blind = <String, String?>{};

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
    final before = local(editionId);
    final blind = _blind.containsKey(editionId);
    _put(
      editionId,
      ReadingPlace(
        location: location,
        fraction: fraction,
        finished: false,
        readAt: _now().millisecondsSinceEpoch,
        pending: true,
        unsure: blind || (before?.unsure ?? false),
        base: blind && !(before?.unsure ?? false) ? _blind[editionId] : before?.base,
        theirs: before?.theirs,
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
        if (place.unsure) {
          final there = await api.get('/editions/$id/reading') as Map<String, dynamic>?;
          // Read on, or answered for, while this was on its way.
          if (local(id)?.readAt != place.readAt) continue;
          if (there != null && there['location'] != place.base && there['location'] != place.location) {
            final theirs = {...there, 'read_at': _now().millisecondsSinceEpoch};
            _put(id, ReadingPlace.fromJson({...place.toJson(), 'theirs': theirs}));
            continue;
          }
        }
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
      final sent = held == null ? null : ReadingPlace.fromJson({...held, 'read_at': place.readAt});
      // The server holds what was read here, so it is known again. A newer place from
      // elsewhere is not one the open book is at.
      if (sent?.location == place.location) _blind.remove(id);
      // Something newer may have been kept while this was on its way.
      final since = local(id);
      if (since?.readAt != place.readAt) {
        if (since != null && sent != null) {
          _put(id, ReadingPlace.fromJson({...since.toJson(), 'unsure': false, 'base': sent.location}));
        }
        continue;
      }
      _put(id, sent);
    }
  }

  /// The newest place known: the server's if it can be asked and nothing here is waiting to
  /// be sent, and otherwise the one on this phone.
  Future<ReadingPlace?> latest(String editionId) async => (await _ask(editionId)).place;

  Future<({ReadingPlace? place, bool answered})> _ask(String editionId) async {
    await flush();
    final kept = local(editionId);
    if (kept != null && kept.pending) return (place: kept, answered: false);
    try {
      final answer = await api.get('/editions/$editionId/reading') as Map<String, dynamic>?;
      final since = local(editionId);
      if (since != null && since.pending) return (place: since, answered: true);
      final place = answer == null
          ? null
          : ReadingPlace.fromJson({...answer, 'read_at': _now().millisecondsSinceEpoch});
      _put(editionId, place);
      return (place: place, answered: true);
    } on ApiException {
      return (place: kept, answered: false);
    } on Unreachable {
      return (place: kept, answered: false);
    }
  }

  /// The place to open a book at. A server that can't be asked within [patience] is not
  /// waited for, and what is then read does not replace a place it turns out to have had.
  /// [onElsewhere] is told of such a place if the server answers after all.
  Future<ReadingPlace?> open(
    String editionId, {
    Duration patience = const Duration(seconds: 4),
    void Function(ReadingPlace)? onElsewhere,
  }) async {
    final base = local(editionId)?.base;
    _blind[editionId] = base;
    final asking = _ask(editionId);
    final answer = await asking
        .then<({ReadingPlace? place, bool answered})?>((found) => found)
        .timeout(patience, onTimeout: () => null);
    if (answer != null) {
      if (answer.answered) _blind.remove(editionId);
      return answer.place;
    }
    final started = local(editionId);
    unawaited(
      asking.then((late) {
        final there = late.place;
        if (late.answered && there != null && !there.pending && there.location != started?.location) {
          onElsewhere?.call(there);
        }
      }),
    );
    return started;
  }

  /// The server's place where it differs from one read here without knowing it.
  ReadingPlace? conflict(String editionId) => local(editionId)?.theirs;

  /// Gives up what was read here for the server's place.
  void takeTheirs(String editionId, ReadingPlace theirs) {
    _blind.remove(editionId);
    _put(editionId, theirs);
  }

  /// Keeps reading from here: what is read is sent, over the server's place.
  Future<void> keepMine(String editionId) {
    _blind.remove(editionId);
    final mine = local(editionId);
    if (mine != null && mine.pending) {
      _put(
        editionId,
        ReadingPlace(
          location: mine.location,
          fraction: mine.fraction,
          finished: mine.finished,
          // Chosen now, so it is the newest.
          readAt: _now().millisecondsSinceEpoch,
          pending: true,
          base: mine.base,
        ),
      );
    }
    return flush();
  }
}
