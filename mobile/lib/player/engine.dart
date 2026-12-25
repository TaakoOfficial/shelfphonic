/// What the player needs from whatever makes the sound.
library;

import 'dart:io';

/// One file to play: a copy on the phone, or one on the server.
class EngineSource {
  EngineSource({
    required this.fileId,
    required this.format,
    this.local,
    this.episode = false,
    this.converted = false,
  });

  /// Have the server convert it: the phone can't play [format].
  final bool converted;

  /// A podcast episode, whose id is [fileId].
  final bool episode;
  final String fileId;
  final String format;
  final File? local;
}

enum EngineStatus { idle, loading, ready, completed }

class EngineState {
  const EngineState({
    this.playing = false,
    this.status = EngineStatus.idle,
    this.index = 0,
    this.offsetMs = 0,
    this.durationMs,
  });

  /// Whether it has been asked to play, and not to pause, by the app or by the system.
  final bool playing;
  final EngineStatus status;
  final int index;

  /// Where in file [index].
  final int offsetMs;

  /// How long that file is, once the player has found out.
  final int? durationMs;
}

abstract class PlayerEngine {
  EngineState get state;

  /// Fires when playing, status or file changes.
  Stream<void> get changes;

  /// What stopped the sound.
  Stream<Object> get errors;

  Future<void> load(List<EngineSource> sources, {required int index, required int offsetMs});

  /// Whether what was loaded is no longer where it was read from, so that it has to be
  /// loaded again: a suspended app may lose the port that streamed files come through.
  Future<bool> moved();
  Future<void> play();
  Future<void> pause();
  Future<void> seek(int index, int offsetMs);
  Future<void> setSpeed(double speed);
  Future<void> stop();
}
