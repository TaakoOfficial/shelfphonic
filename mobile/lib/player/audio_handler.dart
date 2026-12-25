/// The lock screen, the notification and headset buttons.
library;

import 'package:audio_service/audio_service.dart';

import 'player_controller.dart';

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
);

class ShelfphonicAudioHandler extends BaseAudioHandler {
  PlayerController? _player;

  /// Follows one account's player, or none.
  void attach(PlayerController? player) {
    _player?.removeListener(_broadcast);
    _player = player;
    player?.addListener(_broadcast);
    _broadcast();
  }

  @override
  Future<void> play() async => _player?.play();

  @override
  Future<void> pause() async => _player?.pause();

  @override
  Future<void> stop() async {
    await _player?.close();
    await super.stop();
  }

  @override
  Future<void> seek(Duration position) async => _player?.seek(position.inMilliseconds);

  @override
  Future<void> rewind() async => _player?.skip(-skipBack);

  @override
  Future<void> fastForward() async => _player?.skip(skipForward);

  @override
  Future<void> skipToNext() async => _player?.nextChapter();

  @override
  Future<void> skipToPrevious() async => _player?.previousChapter();

  @override
  Future<void> setSpeed(double speed) async => _player?.setSpeed(speed);

  void _broadcast() {
    final player = _player;
    final book = player?.current;
    if (player == null || book == null) {
      if (mediaItem.value != null) mediaItem.add(null);
      playbackState.add(PlaybackState());
      return;
    }
    final title = book.work.summary.title;
    final item = MediaItem(
      id: book.edition.id,
      title: player.chapter?.title ?? title,
      album: title,
      artist: book.work.summary.authors.join(', '),
      duration: Duration(milliseconds: book.timeline.durationMs),
      artUri: book.cover?.uri,
    );
    final shown = mediaItem.value;
    if (shown?.id != item.id || shown?.title != item.title) mediaItem.add(item);
    final chapters = book.timeline.chapters.length > 1;
    final controls = [
      if (chapters) MediaControl.skipToPrevious,
      MediaControl.rewind,
      player.playing ? MediaControl.pause : MediaControl.play,
      MediaControl.fastForward,
      if (chapters) MediaControl.skipToNext,
    ];
    final first = chapters ? 1 : 0;
    playbackState.add(
      PlaybackState(
        controls: controls,
        androidCompactActionIndices: [first, first + 1, first + 2],
        systemActions: const {MediaAction.seek},
        processingState: player.loading ? AudioProcessingState.loading : AudioProcessingState.ready,
        playing: player.playing,
        updatePosition: Duration(milliseconds: player.positionMs),
        speed: player.speed,
      ),
    );
  }
}
