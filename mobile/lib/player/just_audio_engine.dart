import 'dart:async';

import 'package:just_audio/just_audio.dart';

import 'engine.dart';

/// [PlayerEngine] on ExoPlayer and AVPlayer. Calls, alarms and unplugged headphones pause
/// it, which `just_audio` does by itself.
class JustAudioEngine implements PlayerEngine {
  JustAudioEngine(this._urlFor, {required this._prepare}) {
    _subscriptions = [
      _player.playerStateStream.listen((_) => _changes.add(null)),
      _player.currentIndexStream.listen((_) => _changes.add(null)),
      _player.errorStream.listen(_errors.add),
    ];
  }

  /// Where a file on the server is to be read from.
  final Uri Function(String fileId, String format) _urlFor;

  /// Waited for before files are loaded, so that those addresses answer.
  final Future<void> Function() _prepare;

  final _player = AudioPlayer();

  /// The addresses the loaded files on the server are read from.
  Map<EngineSource, Uri> _loaded = {};
  final _changes = StreamController<void>.broadcast();
  final _errors = StreamController<Object>.broadcast();
  late final List<StreamSubscription<Object?>> _subscriptions;

  @override
  Stream<void> get changes => _changes.stream;

  @override
  Stream<Object> get errors => _errors.stream;

  @override
  EngineState get state => EngineState(
    playing: _player.playing,
    status: switch (_player.processingState) {
      ProcessingState.idle => EngineStatus.idle,
      ProcessingState.loading || ProcessingState.buffering => EngineStatus.loading,
      ProcessingState.ready => EngineStatus.ready,
      ProcessingState.completed => EngineStatus.completed,
    },
    index: _player.currentIndex ?? 0,
    offsetMs: _player.position.inMilliseconds,
  );

  @override
  Future<void> load(List<EngineSource> sources, {required int index, required int offsetMs}) async {
    await _prepare();
    _loaded = {
      for (final source in sources)
        if (source.local == null) source: _urlFor(source.fileId, source.format),
    };
    await _player.setAudioSources(
      [
        for (final source in sources)
          source.local == null ? AudioSource.uri(_loaded[source]!) : AudioSource.file(source.local!.path),
      ],
      initialIndex: index,
      initialPosition: Duration(milliseconds: offsetMs),
    );
  }

  @override
  Future<bool> moved() async {
    await _prepare();
    return _loaded.entries.any((e) => _urlFor(e.key.fileId, e.key.format) != e.value);
  }

  // `just_audio` completes this future only when playing stops.
  @override
  Future<void> play() async => unawaited(_player.play());

  @override
  Future<void> pause() => _player.pause();

  @override
  Future<void> seek(int index, int offsetMs) => _player.seek(Duration(milliseconds: offsetMs), index: index);

  @override
  Future<void> setSpeed(double speed) => _player.setSpeed(speed);

  @override
  Future<void> stop() => _player.stop();

  Future<void> dispose() async {
    for (final subscription in _subscriptions) {
      await subscription.cancel();
    }
    await _player.dispose();
  }
}
