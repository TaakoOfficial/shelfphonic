/// The lock screen, the notification, headset buttons and Android Auto.
library;

import 'dart:async';

import 'package:audio_service/audio_service.dart';
import 'package:rxdart/rxdart.dart';

import '../car/car_art.dart';
import '../car/car_library.dart';
import '../downloads/downloads.dart';
import 'player_controller.dart';

/// How many chapters the car's list holds at once. All of a very long book's would be more
/// than Android passes between apps in one piece.
const queueLength = 100;

/// The service stays in the foreground while paused. Android 12 and later don't let an app in
/// the background start it again, as playing on after a phone call would have to.
/// `audio_service` then requires a notification that can be swiped away.
const audioConfig = AudioServiceConfig(
  androidNotificationChannelId: 'app.shelfphonic.playback',
  androidNotificationChannelName: 'Playback',
  androidNotificationOngoing: false,
  androidStopForegroundOnPause: false,
  fastForwardInterval: skipForward,
  rewindInterval: skipBack,
  // A square of this app's colour would be all that shows of the launcher icon.
  androidNotificationIcon: 'drawable/ic_notification',
  artDownscaleWidth: 512,
  artDownscaleHeight: 512,
  // How the car lays out the lists, and that it may show a search.
  androidBrowsableRootExtras: {
    'android.media.browse.CONTENT_STYLE_SUPPORTED': true,
    'android.media.browse.CONTENT_STYLE_BROWSABLE_HINT': 1,
    'android.media.browse.CONTENT_STYLE_PLAYABLE_HINT': 1,
    'android.media.browse.SEARCH_SUPPORTED': true,
  },
);

class ShelfphonicAudioHandler extends BaseAudioHandler {
  ShelfphonicAudioHandler([this.car]) {
    car?.state.addListener(_stateChanged);
    _stateChanged();
  }

  /// What a car may browse. Null where nothing is browsed.
  final CarLibrary? car;

  PlayerController? _player;
  Downloads? _downloads;

  /// Counts what was asked to be played, so that only the latest starts.
  int _turn = 0;

  /// A book is being looked up or opened for the car.
  bool _pending = false;

  /// Why the last one could not be.
  CarProblem? _problem;

  /// The lists a car has asked for, to tell it when they change.
  final _lists = <String, BehaviorSubject<Map<String, dynamic>>>{};
  String? _listed;
  String? _heard;

  /// The book and first chapter of the published queue.
  String? _queued;
  int _firstChapter = 0;

  /// Follows one account's player, or none.
  void attach(PlayerController? player) {
    _player?.removeListener(_broadcast);
    _downloads?.removeListener(_listsChanged);
    _player = player;
    _downloads = player?.downloads;
    player?.addListener(_broadcast);
    _downloads?.addListener(_listsChanged);
    _turn++;
    _pending = false;
    _problem = null;
    _broadcast();
  }

  void _stateChanged() {
    _listsChanged();
    _broadcast();
  }

  /// Signing in or out, the switch for the car and finished downloads change what is listed.
  void _listsChanged() {
    final state = car?.state;
    if (state == null) return;
    final account = state.account;
    final kept = [
      if (state.carAllowed)
        for (final download in account!.downloads.all())
          if (download.complete) download.editionId,
    ];
    final now = '${account?.me.id} ${state.carAllowed} ${state.restoreError != null} $kept';
    if (now == _listed) return;
    _listed = now;
    for (final list in _lists.keys.toList()) {
      _relist(list);
    }
  }

  void _relist(String parentId) => _lists[parentId]?.add(const {});

  @override
  ValueStream<Map<String, dynamic>> subscribeToChildren(String parentMediaId) =>
      // Without a first value, which would have the car ask twice for every list. Only
      // lists that exist are remembered: any app may ask for any name.
      _lists[parentMediaId] ??
      (_lists.length < 500 ? _lists[parentMediaId] = BehaviorSubject() : BehaviorSubject());

  @override
  Future<List<MediaItem>> getChildren(String parentMediaId, [Map<String, dynamic>? options]) async =>
      await car?.children(parentMediaId, onArt: () => _relist(parentMediaId)) ?? const [];

  @override
  Future<List<MediaItem>> search(String query, [Map<String, dynamic>? extras]) async =>
      await car?.search(query) ?? const [];

  @override
  Future<void> playFromMediaId(String mediaId, [Map<String, dynamic>? extras]) async {
    final car = this.car;
    if (car != null) await _choose(() => car.choose(mediaId));
  }

  @override
  Future<void> playFromSearch(String query, [Map<String, dynamic>? extras]) async {
    final car = this.car;
    if (car == null) return;
    if (query.trim().isEmpty && _player?.current != null) return play();
    await _choose(() => car.chooseBySearch(query, extras));
  }

  Future<void> _choose(Future<CarChoice> Function() pick) async {
    final turn = ++_turn;
    final before = _player?.current;
    _pending = true;
    _problem = null;
    _broadcast();
    try {
      final choice = await pick();
      if (turn != _turn || car!.state.account != choice.account) return;
      final player = choice.account.player;
      // Another book was opened on the phone meanwhile: that is the later wish.
      if (player.current != null && player.current != before) return;
      if (player.current?.id == choice.book.id) {
        await player.play();
      } else {
        await player.open(choice.book);
      }
    } on CarProblem catch (problem) {
      if (turn == _turn) _problem = problem;
    } finally {
      if (turn == _turn) {
        _pending = false;
        _broadcast();
      }
    }
  }

  /// Plays on, or if nothing is open and the car is allowed, opens the last book.
  @override
  Future<void> play() async {
    final player = _player;
    // The next book of a series is announced: play starts it now.
    if (player?.continuation?.upNext != null) return player!.continuation!.playUpNext();
    if (player?.current != null) {
      _problem = null;
      return player!.play();
    }
    final car = this.car;
    if (car == null) return;
    await car.state.restored;
    if (car.state.carAllowed) await _choose(car.resume);
  }

  @override
  Future<void> pause() async {
    // Pausing while a book is being looked up means not to start it.
    if (_pending && _player?.current == null) {
      _turn++;
      _pending = false;
      _broadcast();
    }
    if (_player?.continuation?.upNext != null) return _player!.continuation!.stay();
    await _player?.pause();
  }

  @override
  Future<void> stop() async {
    _turn++;
    _pending = false;
    _problem = null;
    await _player?.close();
    _broadcast();
    await super.stop();
  }

  @override
  Future<void> seek(Duration position) async => _player?.seek(position.inMilliseconds);

  @override
  Future<void> rewind() async => _player?.skip(-skipBack);

  @override
  Future<void> fastForward() async => _player?.skip(skipForward);

  bool get _hasChapters => (_player?.current?.timeline.chapters.length ?? 0) > 1;

  // A car's wheel has these two buttons: without chapters they skip.
  @override
  Future<void> skipToNext() async => _hasChapters ? _player?.nextChapter() : _player?.skip(skipForward);

  @override
  Future<void> skipToPrevious() async => _hasChapters ? _player?.previousChapter() : _player?.skip(-skipBack);

  /// A chapter picked from the car's list.
  @override
  Future<void> skipToQueueItem(int index) async {
    final chapters = _player?.current?.timeline.chapters;
    final chapter = _firstChapter + index;
    if (chapters == null || index < 0 || chapter >= chapters.length) return;
    await _player?.seek(chapters[chapter].startMs);
  }

  @override
  Future<void> setSpeed(double speed) async => _player?.setSpeed(speed.clamp(speeds.first, speeds.last));

  /// The chapters around this one, for the car. Returns where this one is among them.
  int? _queueChapters(NowPlaying book, int current) {
    final chapters = book.timeline.chapters;
    if (car?.state.carAllowed != true || chapters.length < 2 || current < 0) {
      if (_queued != null) queue.add(const []);
      _queued = null;
      return null;
    }
    final here = '${book.id} ';
    if (_queued?.startsWith(here) != true ||
        current < _firstChapter ||
        current >= _firstChapter + queueLength) {
      final last = chapters.length > queueLength ? chapters.length - queueLength : 0;
      _firstChapter = (current - queueLength ~/ 4).clamp(0, last);
    }
    final wanted = '$here$_firstChapter';
    if (_queued != wanted) {
      _queued = wanted;
      queue.add([
        for (var i = _firstChapter; i < chapters.length && i < _firstChapter + queueLength; i++)
          MediaItem(
            id: 'chapter:${book.id}:$i',
            title: chapters[i].title,
            album: book.title,
            duration: Duration(
              milliseconds:
                  (i + 1 < chapters.length ? chapters[i + 1].startMs : book.timeline.durationMs) -
                  chapters[i].startMs,
            ),
          ),
      ]);
    }
    return current - _firstChapter;
  }

  void _broadcast() {
    final player = _player;
    final book = player?.current;
    if (book?.id != _heard) {
      _heard = book?.id;
      _relist(continueId);
      _relist(recentId);
    }
    if (player == null || book == null) {
      if (mediaItem.value != null) mediaItem.add(null);
      if (_queued != null) queue.add(const []);
      _queued = null;
      final problem = _problem;
      // Going idle ends the service, which looking for a book must not do.
      playbackState.add(
        _pending
            ? PlaybackState(processingState: AudioProcessingState.loading)
            : problem != null
            ? _failed(problem.message, needsPhone: problem.needsPhone)
            : PlaybackState(),
      );
      return;
    }
    final title = book.title;
    final cover = book.cover;
    final state = car?.state;
    final item = MediaItem(
      id: book.id,
      title: player.chapter?.title ?? title,
      album: title,
      artist: book.artist,
      duration: book.timeline.known ? Duration(milliseconds: book.timeline.durationMs) : null,
      artUri: cover == null
          ? null
          : (state != null && state.carAllowed ? publishCarArt(state.carArt, cover) : null) ?? cover.uri,
    );
    final shown = mediaItem.value;
    if (shown?.id != item.id || shown?.title != item.title || shown?.artUri != item.artUri) {
      mediaItem.add(item);
    }
    final chapters = book.timeline.chapters.length > 1;
    final controls = [
      if (chapters) MediaControl.skipToPrevious,
      MediaControl.rewind,
      player.playing ? MediaControl.pause : MediaControl.play,
      MediaControl.fastForward,
      if (chapters) MediaControl.skipToNext,
    ];
    final first = chapters ? 1 : 0;
    final queueIndex = _queueChapters(book, player.chapterIndex);
    // The player's own words can name the server, which other apps are not told.
    final error = player.error != null
        ? "This book couldn't be played. Open Shelfphonic on your phone."
        : player.playing
        ? null
        : _problem?.message;
    playbackState.add(
      PlaybackState(
        controls: controls,
        androidCompactActionIndices: [first, first + 1, first + 2],
        systemActions: const {MediaAction.seek},
        processingState: error != null
            ? AudioProcessingState.error
            : player.loading
            ? AudioProcessingState.loading
            : AudioProcessingState.ready,
        errorCode: error == null ? null : 1,
        errorMessage: error,
        playing: player.playing,
        updatePosition: Duration(milliseconds: player.positionMs),
        speed: player.speed,
        queueIndex: queueIndex,
      ),
    );
  }

  /// Android's codes for an error of the app, and for one that signing in would end.
  PlaybackState _failed(String message, {required bool needsPhone}) => PlaybackState(
    processingState: AudioProcessingState.error,
    errorCode: needsPhone ? 3 : 1,
    errorMessage: message,
  );
}
