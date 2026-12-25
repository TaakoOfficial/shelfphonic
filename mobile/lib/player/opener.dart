/// Fetches what is needed to play something named by its identifiers: from the server, or
/// without a connection from the copy on the phone.
library;

import '../api/client.dart';
import '../api/errors.dart';
import '../api/models.dart';
import '../data/covers.dart';
import '../downloads/downloads.dart';
import 'player_controller.dart';

/// It was removed, or this account may no longer have it.
class Gone implements Exception {
  @override
  String toString() => 'Gone';
}

class Opener {
  Opener({required this.api, required this.downloads, required this.covers});
  final ApiClient api;
  final Downloads downloads;
  final Covers covers;

  /// Throws [Gone], [Unreachable] or [ApiException].
  Future<NowPlaying> book(String workId, String editionId) async {
    WorkDetail work;
    try {
      work = WorkDetail.fromJson(await api.get('/works/$workId') as Map<String, dynamic>);
    } on ApiException catch (error) {
      if (error.status == 403 || error.status == 404) throw Gone();
      rethrow;
    } on Unreachable {
      final kept = downloads.find(editionId);
      if (kept == null || !kept.complete) rethrow;
      work = kept.work!;
    }
    final edition = work.playable.where((e) => e.id == editionId).firstOrNull;
    if (edition == null) throw Gone();
    return NowPlaying(work, edition, cover: await covers.file(work.summary));
  }

  Future<NowPlaying> episode(String episodeId) async {
    EpisodeDetail found;
    try {
      found = EpisodeDetail.fromJson(await api.get('/episodes/$episodeId') as Map<String, dynamic>);
    } on ApiException catch (error) {
      if (error.status == 403 || error.status == 404) throw Gone();
      rethrow;
    } on Unreachable {
      final kept = downloads.find(episodeId);
      if (kept == null || !kept.complete || kept.episode == null) rethrow;
      found = kept.episode!;
    }
    return NowPlaying.episode(
      found,
      cover: await covers.podcast(found.episode.podcastId, found.coverVersion),
    );
  }
}
