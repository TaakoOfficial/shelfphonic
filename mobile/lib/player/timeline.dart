/// A recording is several files; positions are in the whole of it, as the server keeps them.
library;

import '../api/models.dart';

class Track {
  Track(this.fileId, this.format, this.startMs, this.durationMs);
  final String fileId;
  final String format;
  final int startMs;
  final int durationMs;
}

class Timeline {
  Timeline(List<MediaFile> files, this.chapters) : tracks = [] {
    var start = 0;
    for (final file in files) {
      final duration = file.durationMs ?? 0;
      if (duration <= 0) continue;
      tracks.add(Track(file.id, file.format, start, duration));
      start += duration;
    }
    durationMs = start;
  }

  final List<Track> tracks;
  final List<Chapter> chapters;
  late int durationMs;

  /// Whether [durationMs] is what a player or a scan found, and not a stand-in.
  bool known = true;

  /// How long an episode whose length nobody has said is taken to be: the most the server
  /// takes, so that no place in it is cut short.
  static const unknownMs = 14 * 24 * 60 * 60 * 1000;

  /// One file whose length may be no more than what a feed says.
  Timeline.single(String fileId, String format, int? listedMs)
    : tracks = [Track(fileId, format, 0, listedMs != null && listedMs > 0 ? listedMs : unknownMs)],
      chapters = const [] {
    durationMs = tracks.single.durationMs;
    known = durationMs != unknownMs;
  }

  /// Takes the length the player found for the only file.
  void measure(int ms) {
    durationMs = ms;
    known = true;
    tracks[0] = Track(tracks[0].fileId, tracks[0].format, 0, ms);
  }

  /// The file holding a position, and where in it.
  (int, int) locate(int positionMs) {
    final at = positionMs.clamp(0, durationMs);
    var index = tracks.lastIndexWhere((t) => t.startMs <= at);
    if (index < 0) index = 0;
    return (index, at - tracks[index].startMs);
  }

  int positionOf(int index, int offsetMs) {
    final track = tracks[index.clamp(0, tracks.length - 1)];
    return track.startMs + offsetMs.clamp(0, track.durationMs);
  }

  /// The chapter heard at a position, or -1 for a book without chapters.
  int chapterAt(int positionMs) {
    if (chapters.isEmpty) return -1;
    final index = chapters.lastIndexWhere((c) => c.startMs <= positionMs);
    return index < 0 ? 0 : index;
  }
}
