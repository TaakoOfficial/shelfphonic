/// What plays after something ends: the queue, then the rest of the list being played, then
/// the next book of the series (docs/decisions/0035-continuous-listening.md).
library;

import 'dart:async';

import 'package:flutter/foundation.dart';

import '../api/errors.dart';
import '../downloads/downloads.dart';
import 'opener.dart';
import 'play_queue.dart';
import 'player_controller.dart';
import 'series.dart';

/// How long the next book of a series is announced before it starts.
const countdown = Duration(seconds: 10);

/// One book waiting its turn in the list being played.
typedef Queued = ({String workId, String editionId});

class Continuation extends ChangeNotifier {
  Continuation({
    required this.player,
    required this.queue,
    required this.opener,
    required this.downloads,
    required this.series,
    DateTime Function()? now,
    this.ticking = true,
  }) : _now = now ?? DateTime.now {
    player.continuation = this;
  }

  final PlayerController player;
  final PlayQueue queue;
  final Opener opener;
  final Downloads downloads;

  /// Whether to go on to the next book of a series.
  final bool Function() series;
  final DateTime Function() _now;
  final bool ticking;

  UpNext? _upNext;
  DateTime? _startsAt;
  Timer? _timer;
  SleepTimer? _sleep;
  bool _disposed = false;

  /// Raised to drop a search, or an opening, that is no longer wanted.
  int _turn = 0;

  UpNext? get upNext => _upNext;
  int get secondsLeft => _startsAt == null
      ? 0
      : (_startsAt!.difference(_now()).inMilliseconds / 1000).ceil().clamp(0, countdown.inSeconds);

  /// Something worth saying that is not about what is playing.
  String? note;

  /// Calls off what was about to start.
  void stay() {
    _turn++;
    _timer?.cancel();
    if (_upNext == null) return;
    _upNext = null;
    _startsAt = null;
    notifyListeners();
  }

  /// Something else was opened.
  void opened(String id) {
    stay();
    note = null;
    queue.remove(id);
  }

  /// Plays through a list from [from].
  Future<void> playList(List<Queued> list, int from) async {
    final turn = _turn;
    final first = list[from];
    final book = await opener.book(first.workId, first.editionId);
    if (turn != _turn || _disposed) return;
    await player.open(book, rest: list.sublist(from + 1), listed: true);
  }

  /// The player reached the end of something while playing. [sleep] is the timer that was set.
  Future<void> ended(SleepTimer? sleep) async {
    // Stopping at the end of the chapter, or a timer that has run out, stops everything.
    if (sleep != null && (sleep.until == null || !_now().isBefore(sleep.until!))) return;
    _sleep = sleep;
    if (queue.items.isNotEmpty) return playNext();
    final rest = player.rest;
    if (rest.isNotEmpty) {
      final turn = _turn;
      final next = rest.first;
      try {
        final book = await opener.book(next.workId, next.editionId);
        if (turn != _turn || _disposed) return;
        await player.open(book, rest: rest.sublist(1), listed: true);
        player.keepSleep(sleep);
      } on Gone {
        _say('The next book of the list is no longer available.');
      } on ApiException catch (error) {
        _say('The next book of the list could not be opened. ${error.message}');
      } on Unreachable catch (error) {
        _say('The next book of the list could not be opened. ${error.message}');
      }
      return;
    }
    if (!player.listed && player.current?.work != null && series()) await _announce();
  }

  /// Starts the first thing in the queue, taking off what is no longer there.
  Future<void> playNext() async {
    final sleep = _sleep ?? player.sleep;
    _sleep = null;
    // The list being played carries on after what was lined up.
    final rest = player.rest;
    final listed = player.listed;
    final gone = <String>[];
    stay();
    final turn = _turn;
    for (final item in queue.items) {
      try {
        final next = item.episode ? await opener.episode(item.id) : await opener.book(item.page, item.id);
        if (turn != _turn || _disposed) return;
        await player.open(next, rest: rest, listed: listed);
        if (sleep?.until == null || _now().isBefore(sleep!.until!)) player.keepSleep(sleep);
        break;
      } on Gone {
        queue.remove(item.id);
        gone.add(item.title);
      } on ApiException catch (error) {
        _say('"${item.title}" could not be opened. ${error.message}');
        break;
      } on Unreachable catch (error) {
        _say('"${item.title}" could not be opened. ${error.message}');
        break;
      }
    }
    if (gone.isNotEmpty) _say('No longer available, so taken off the queue: ${gone.join(', ')}.');
  }

  void _say(String text) {
    if (_disposed) return;
    note = text;
    notifyListeners();
  }

  void dismissNote() {
    note = null;
    notifyListeners();
  }

  Future<void> _announce() async {
    final book = player.current;
    final work = book?.work;
    if (work == null) return;
    final turn = ++_turn;
    UpNext? found;
    try {
      found = await nextInSeries(opener.api, downloads, work, book!.edition!.narrators);
    } on Exception {
      // Nothing to say if it can't be looked up; the book has ended either way.
      return;
    }
    if (turn != _turn || found == null || _disposed) return;
    _upNext = found;
    _startsAt = _now().add(countdown);
    if (ticking) _timer = Timer.periodic(const Duration(milliseconds: 250), (_) => unawaited(tick()));
    notifyListeners();
  }

  /// Counts down to the announced book.
  Future<void> tick() async {
    if (_upNext == null) return;
    final until = _sleep?.until;
    if ((until != null && !_now().isBefore(until)) || !series()) return stay();
    if (_now().isBefore(_startsAt!)) {
      notifyListeners();
    } else {
      await playUpNext();
    }
  }

  /// Starts what was announced, or what has been put in the queue since.
  Future<void> playUpNext() async {
    final next = _upNext;
    if (next == null) return;
    stay();
    if (queue.items.isNotEmpty) return playNext();
    final turn = _turn;
    final sleep = _sleep;
    try {
      final book = await opener.book(next.workId, next.editionId);
      if (turn != _turn || _disposed) return;
      await player.open(book);
      if (sleep?.until == null || _now().isBefore(sleep!.until!)) player.keepSleep(sleep);
    } on Gone {
      _say('"${next.title}" is no longer available.');
    } on ApiException catch (error) {
      _say('"${next.title}" could not be opened. ${error.message}');
    } on Unreachable catch (error) {
      _say('"${next.title}" could not be opened. ${error.message}');
    }
  }

  @override
  void notifyListeners() {
    if (!_disposed) super.notifyListeners();
  }

  @override
  void dispose() {
    _disposed = true;
    _timer?.cancel();
    super.dispose();
  }
}
