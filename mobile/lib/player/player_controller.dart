/// The one book playing: where it is, what is saved of that, and when it stops.
library;

import 'dart:async';
import 'dart:io';

import 'package:flutter/foundation.dart';

import '../api/client.dart';
import '../api/errors.dart';
import '../api/models.dart';
import '../downloads/downloads.dart';
import '../progress/progress_sync.dart';
import 'engine.dart';
import 'timeline.dart';

const skipBack = Duration(seconds: 15);
const skipForward = Duration(seconds: 30);
const speeds = [0.75, 1.0, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0];

const _saveEvery = Duration(seconds: 10);
const _holdEvery = Duration(seconds: 30);

/// How long starting to play waits to hear of a newer position.
const _patience = Duration(seconds: 4);

/// After a pause this long, another device may have moved on.
const _recheckAfter = Duration(minutes: 1);

/// What to stop at: a moment, or the end of the chapter being heard.
class SleepTimer {
  SleepTimer.at(DateTime this.until);
  SleepTimer.endOfChapter() : until = null;
  final DateTime? until;
}

class NowPlaying {
  NowPlaying(this.work, this.edition, {this.cover}) : timeline = Timeline(edition.files, edition.chapters);
  final WorkDetail work;
  final Edition edition;
  final Timeline timeline;

  /// A copy of the cover on this phone, for the lock screen.
  final File? cover;
}

class PlayerController extends ChangeNotifier {
  PlayerController({
    required this.engine,
    required this.progress,
    required this.api,
    required this.downloads,
    DateTime Function()? now,
    this.onSpeed,
    this._speed = 1,
    bool ticking = true,
  }) : _now = now ?? DateTime.now {
    _subscriptions = [engine.changes.listen((_) => _changed()), engine.errors.listen(_failed)];
    if (ticking) _ticker = Timer.periodic(const Duration(seconds: 1), (_) => tick());
  }

  final PlayerEngine engine;
  final ProgressSync progress;
  final ApiClient api;
  final Downloads downloads;
  final DateTime Function() _now;

  /// Called with a speed the listener chose, to keep it.
  final void Function(double)? onSpeed;

  late final List<StreamSubscription<Object?>> _subscriptions;
  Timer? _ticker;

  NowPlaying? _current;
  int _position = 0;
  bool _playing = false;
  bool _loading = false;
  String? _error;
  double _speed;
  SleepTimer? _sleep;

  /// The server's time of the position playback started from.
  int _known = 0;

  /// Whether something was heard or chosen that has not been saved. Only then is a report
  /// made: opening a book must not count as being somewhere newer.
  bool _dirty = false;

  /// False once the listener pauses, so that a book still loading then does not start.
  bool _wanted = false;
  bool _disposed = false;

  /// The engine must load the files again before it can play.
  bool _reload = false;
  int _opening = 0;

  /// Set while the saved place of the book being opened is not yet known.
  Completer<void>? _placing;
  DateTime? _savedAt;
  DateTime? _heldAt;
  DateTime? _pausedAt;

  NowPlaying? get current => _current;
  int get positionMs => _position;
  bool get playing => _playing;
  bool get loading => _loading;
  String? get error => _error;
  double get speed => _speed;
  SleepTimer? get sleep => _sleep;

  int get chapterIndex => _current?.timeline.chapterAt(_position) ?? -1;

  Chapter? get chapter {
    final index = chapterIndex;
    return index < 0 ? null : _current!.timeline.chapters[index];
  }

  bool get _streamed =>
      _current!.timeline.tracks.any((t) => downloads.fileFor(_current!.edition.id, t.fileId) == null);

  List<EngineSource> _sources() => [
    for (final track in _current!.timeline.tracks)
      EngineSource(
        fileId: track.fileId,
        format: track.format,
        local: downloads.fileFor(_current!.edition.id, track.fileId),
      ),
  ];

  /// Starts a book where the person left it, or at [at].
  Future<void> open(NowPlaying book, {int? at}) async {
    _wanted = true;
    await close();
    final turn = ++_opening;
    _current = book;
    _position = 0;
    _loading = true;
    _error = null;
    notifyListeners();
    final placing = _placing = Completer<void>();
    try {
      // A slow network must not hold up a book that is on the phone.
      final id = book.edition.id;
      final left = await progress.latest(id).timeout(_patience, onTimeout: () => progress.local(id));
      if (turn != _opening) return;
      _known = left?.serverAt ?? 0;
      _position = at ?? (left == null || left.finished == true ? 0 : left.positionMs);
      _position = _position.clamp(0, book.timeline.durationMs);
      // A chosen place is where the person now is.
      _dirty = at != null;
    } finally {
      if (_placing == placing) _placing = null;
      placing.complete();
    }
    await _start(turn);
  }

  /// Waits for the saved place, so that moving from it can't be taken for moving from the
  /// start and replace it. False if the book was put away meanwhile.
  Future<bool> _placed() async {
    final book = _current;
    final placing = _placing;
    if (placing != null) await placing.future;
    return book != null && _current == book;
  }

  Future<void> _start(int turn) async {
    var from = _position;
    final (index, offset) = _current!.timeline.locate(from);
    _loading = true;
    _reload = false;
    notifyListeners();
    try {
      await engine.load(_sources(), index: index, offsetMs: offset);
      if (turn != _opening) return;
      await engine.setSpeed(_speed);
      // Somewhere else may have been chosen while it loaded.
      while (turn == _opening && from != _position) {
        from = _position;
        final (index, offset) = _current!.timeline.locate(from);
        await engine.seek(index, offset);
      }
      if (turn != _opening) return;
      _loading = false;
      _savedAt = _now();
      _pausedAt = null;
      notifyListeners();
      if (_wanted) await engine.play();
    } on Object catch (error) {
      if (turn == _opening) await _failed(error);
    }
  }

  Future<void> play() async {
    final book = _current;
    if (book == null) return;
    _error = null;
    _wanted = true;
    // A book still loading starts by itself.
    if (_loading) return;
    if (_position >= book.timeline.durationMs) {
      _position = 0;
      _reload = true;
    }
    if (!_reload && _streamed && await engine.moved()) _reload = true;
    if (_current != book) return;
    final paused = _pausedAt;
    _pausedAt = null;
    if (paused != null && _now().difference(paused) > _recheckAfter) await _catchUp();
    if (_current != book) return;
    if (_reload) return _start(_opening);
    _savedAt = _now();
    await engine.play();
  }

  /// Moves on if this person listened further, or went back, somewhere else.
  Future<void> _catchUp() async {
    final id = _current!.edition.id;
    // Without a quick answer, carry on from here.
    final latest = await progress.latest(id).timeout(_patience, onTimeout: () => null);
    final at = latest?.serverAt;
    if (_current?.edition.id != id || at == null || at <= _known) return;
    _known = at;
    _position = latest!.positionMs.clamp(0, _current!.timeline.durationMs);
    if (!_reload) {
      final (index, offset) = _current!.timeline.locate(_position);
      await engine.seek(index, offset);
    }
    notifyListeners();
  }

  Future<void> pause() async {
    _wanted = false;
    // A timed sleep is over once the sound stops some other way.
    if (_sleep?.until != null) _sleep = null;
    await engine.pause();
  }

  Future<void> toggle() => _playing ? pause() : play();

  Future<void> seek(int positionMs) async {
    if (_placing != null && !await _placed()) return;
    final book = _current;
    if (book == null) return;
    _position = positionMs.clamp(0, book.timeline.durationMs);
    _dirty = true;
    notifyListeners();
    if (!_loading && !_reload) {
      final (index, offset) = book.timeline.locate(_position);
      await engine.seek(index, offset);
    }
    await _save();
  }

  Future<void> skip(Duration by) async {
    if (_placing != null && !await _placed()) return;
    await seek(_position + by.inMilliseconds);
  }

  Future<void> nextChapter() async {
    if (_placing != null && !await _placed()) return;
    final next = chapterIndex + 1;
    if (next > 0 && next < _current!.timeline.chapters.length) {
      await seek(_current!.timeline.chapters[next].startMs);
    }
  }

  /// To the start of this chapter, or of the one before if it has only just begun.
  Future<void> previousChapter() async {
    if (_placing != null && !await _placed()) return;
    final here = chapter;
    if (here == null) return seek(0);
    final index = chapterIndex;
    final begun = _position - here.startMs < 3000;
    await seek(begun && index > 0 ? _current!.timeline.chapters[index - 1].startMs : here.startMs);
  }

  Future<void> setSpeed(double speed) async {
    _speed = speed;
    onSpeed?.call(speed);
    notifyListeners();
    await engine.setSpeed(speed);
  }

  /// Null turns it off.
  void setSleep(Duration? after) {
    _sleep = after == null ? null : SleepTimer.at(_now().add(after));
    notifyListeners();
  }

  void sleepAtEndOfChapter() {
    _sleep = SleepTimer.endOfChapter();
    notifyListeners();
  }

  /// Puts the player away, saving where it was. Does not wait for the server: the position
  /// is on the phone before this returns, and is sent when it can be.
  Future<void> close() async {
    final book = _current;
    if (book == null) return;
    _opening++;
    unawaited(_save());
    _current = null;
    _playing = false;
    _loading = false;
    _error = null;
    _sleep = null;
    _dirty = false;
    notifyListeners();
    await engine.stop();
    unawaited(_quietly(() => api.delete('/streams/${book.edition.id}')));
  }

  /// Reads where the engine is. Called every second.
  Future<void> tick() async {
    final book = _current;
    final state = engine.state;
    if (book == null || _loading || _reload || !_playing || state.status != EngineStatus.ready) return;
    final before = chapterIndex;
    final position = book.timeline.positionOf(state.index, state.offsetMs);
    if (position != _position) _dirty = true;
    _position = position;
    final slept = _sleep == null
        ? false
        : _sleep!.until == null
        ? chapterIndex == before + 1
        : !_now().isBefore(_sleep!.until!);
    notifyListeners();
    if (slept) {
      _sleep = null;
      await engine.pause();
      return;
    }
    final now = _now();
    if (_savedAt == null || now.difference(_savedAt!) >= _saveEvery) await _save();
    if (_heldAt == null || now.difference(_heldAt!) >= _holdEvery) await _hold(true);
  }

  /// The engine started, stopped, changed file or ended, perhaps because of a call, a
  /// headset or the lock screen.
  Future<void> _changed() async {
    final book = _current;
    if (book == null || _loading || _reload) return;
    final state = engine.state;
    if (state.status == EngineStatus.completed) {
      if (!_playing) return;
      _playing = false;
      _position = book.timeline.durationMs;
      _dirty = true;
      _sleep = null;
      notifyListeners();
      await engine.pause();
      await _save();
      await _hold(false);
      return;
    }
    if (state.playing == _playing) return;
    _playing = state.playing;
    notifyListeners();
    if (_playing) {
      _savedAt = _now();
      await _hold(true);
    } else {
      _pausedAt = _now();
      if (state.status == EngineStatus.ready) {
        final position = book.timeline.positionOf(state.index, state.offsetMs);
        if (position != _position) _dirty = true;
        _position = position;
        notifyListeners();
      }
      await _save();
      await _hold(false);
    }
  }

  Future<void> _save() async {
    final book = _current;
    if (book == null || !_dirty) return;
    _dirty = false;
    _savedAt = _now();
    await progress.record(book.edition.id, _position);
    final held = progress.local(book.edition.id);
    // What this phone just said is not news to catch up with.
    if (held?.serverAt != null && held!.positionMs == _position) _known = held.serverAt!;
  }

  /// Keeps one of the account's places for what is playing, or says it is paused. An
  /// account may be held to a number of things at once. A kept copy takes no place.
  Future<void> _hold(bool playing) async {
    final book = _current;
    if (book == null || !_streamed) return;
    _heldAt = _now();
    try {
      await api.put('/streams/${book.edition.id}', {'playing': playing});
    } on ApiException catch (error) {
      if (error.code == 'stream_limit' && _current == book) {
        _error = error.message;
        notifyListeners();
        await engine.pause();
      }
    } on Unreachable {
      // Heard again when the connection returns.
    }
  }

  Future<void> _quietly(Future<void> Function() request) async {
    try {
      await request();
    } on ApiException {
      // Nothing depends on it.
    } on Unreachable {
      // Likewise.
    }
  }

  Future<void> _failed(Object error) async {
    final book = _current;
    if (book == null || _reload) return;
    _reload = true;
    _loading = false;
    _playing = false;
    _error = "This book couldn't be played.";
    notifyListeners();
    await engine.pause();
    // Ask what the server says, since the engine can't.
    if (_streamed) {
      try {
        await api.put('/streams/${book.edition.id}', {'playing': true});
        _error = "This phone can't play this book's audio files, or the server couldn't send them.";
      } on ApiException catch (refusal) {
        _error = refusal.message;
      } on Unreachable catch (lost) {
        _error = lost.message;
      }
    }
    if (_current == book) notifyListeners();
    await _save();
  }

  @override
  void notifyListeners() {
    // An answer may arrive after the account was signed out.
    if (!_disposed) super.notifyListeners();
  }

  @override
  void dispose() {
    _disposed = true;
    _ticker?.cancel();
    for (final subscription in _subscriptions) {
      subscription.cancel();
    }
    super.dispose();
  }
}
