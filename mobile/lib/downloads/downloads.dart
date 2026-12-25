/// Books kept on the phone, for accounts allowed to download. A download can stop and
/// carry on: each file is written to a `.part` file and the rest is asked for by byte range.
library;

import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:http/http.dart' as http;

import '../api/client.dart';
import '../api/errors.dart';
import '../api/models.dart';
import '../data/json_file.dart';
import '../reader/book.dart';
import '../reader/chapter.dart';

/// A recording of a book, or a podcast episode, kept or being kept.
class Download {
  Download({
    this.work,
    this.episode,
    required this.editionId,
    required this.complete,
    required this.received,
  });

  /// The book, unless this is an episode.
  final WorkDetail? work;
  final EpisodeDetail? episode;

  /// The edition, or the episode's id.
  final String editionId;
  final bool complete;

  /// Bytes on the phone, of [size].
  final int received;

  Edition get edition => work!.editions.firstWhere((e) => e.id == editionId);

  String get title => work?.summary.title ?? episode!.episode.title;

  /// Unknown for an episode whose feed does not say.
  int? get size => episode != null
      ? episode!.episode.size
      // An ebook is kept in parts, whose size the server does not say beforehand.
      : edition.kind == 'ebook'
      ? null
      : edition.tracks.fold<int>(0, (sum, file) => sum + file.size);
}

/// One file to fetch, and where the server gives it from.
typedef _Wanted = BookPart;

/// Says what is wanted. It may [fetch] some of it first, to find out the rest.
typedef _Listing = Future<List<_Wanted>> Function(Future<File> Function(_Wanted) fetch);

class _Cancelled implements Exception {}

typedef _Running = ({Completer<void> stop, Completer<void> done});

/// [source] until [stop], so that a download waiting on a silent server lets go at once.
Stream<T> _until<T>(Stream<T> source, Future<void> stop) {
  late final StreamController<T> out;
  StreamSubscription<T>? from;
  out = StreamController<T>(
    onListen: () {
      from = source.listen(out.add, onError: out.addError, onDone: out.close);
      unawaited(
        stop.then((_) {
          if (out.isClosed) return;
          unawaited(from?.cancel());
          out.addError(_Cancelled());
          unawaited(out.close());
        }),
      );
    },
    onPause: () => from?.pause(),
    onResume: () => from?.resume(),
    onCancel: () => from?.cancel(),
  );
  return out.stream;
}

class Downloads extends ChangeNotifier {
  Downloads({required this.api, required this.directory, this.onBook})
    : _manifest = JsonFile(File('${directory.path}/downloads.json'));

  final ApiClient api;
  final Directory directory;
  final JsonFile _manifest;

  /// Told of each ebook as it is fetched, so that the person's place in it can be kept too.
  final Future<void> Function(String editionId)? onBook;

  /// Editions being fetched now.
  final Map<String, _Running> _running = {};
  bool _closed = false;

  /// Why the last attempt at an edition stopped.
  final Map<String, String> errors = {};

  bool isRunning(String editionId) => _running.containsKey(editionId);

  File _fileOf(String editionId, String fileId) =>
      File('${directory.path}/books/${safeId(editionId)}/${safeId(fileId)}');

  Download? find(String editionId) {
    final entry = _manifest.read()[editionId] as Map<String, dynamic>?;
    if (entry == null) return null;
    final work = entry['work'] == null ? null : WorkDetail.fromJson(entry['work'] as Map<String, dynamic>);
    final episode = entry['episode'] == null
        ? null
        : EpisodeDetail.fromJson(entry['episode'] as Map<String, dynamic>);
    var complete = true;
    var received = 0;
    final book = work?.editions.firstWhere((e) => e.id == editionId).kind == 'ebook';
    final List<_Wanted> files;
    if (book) {
      // Which parts there are is known once the book has been looked into.
      final parts = entry['parts'] as List?;
      complete = parts != null;
      files = [
        for (final id in parts ?? const ['book']) (id: id as String, path: '', query: null),
      ];
    } else {
      files = _filesOf(editionId, work);
    }
    for (final file in files) {
      final done = fileFor(editionId, file.id);
      if (done != null) {
        received += done.lengthSync();
      } else {
        complete = false;
        final part = File('${_fileOf(editionId, file.id).path}.part');
        if (part.existsSync()) received += part.lengthSync();
      }
    }
    return Download(
      work: work,
      episode: episode,
      editionId: editionId,
      complete: complete,
      received: received,
    );
  }

  static List<_Wanted> _filesOf(String editionId, WorkDetail? work) => work == null
      // Asked to be kept, so that the server checks the permission and holds no place.
      ? [
          (id: editionId, path: '/episodes/${safeId(editionId)}/stream', query: const {'keep': 'true'}),
        ]
      : [
          for (final file in work.editions.firstWhere((e) => e.id == editionId).tracks)
            (id: file.id, path: '/files/${safeId(file.id)}/content', query: null),
        ];

  List<Download> all() => [for (final id in _manifest.read().keys) find(id)!];

  /// The file of a kept book, or null if it is not all here.
  File? fileFor(String editionId, String fileId) {
    final file = _fileOf(editionId, fileId);
    if (file.existsSync()) return file;
    // It may have been given an ending since, see [audioFor].
    if (!file.parent.existsSync()) return null;
    final named = '${safeId(fileId)}.';
    for (final other in file.parent.listSync().whereType<File>()) {
      final name = other.uri.pathSegments.last;
      if (name.startsWith(named) && _ending.hasMatch(name.substring(named.length))) return other;
    }
    return null;
  }

  static final _ending = RegExp(r'^(?!part$|etag$)[a-z0-9]{1,5}$');

  /// [fileFor] for a player. AVPlayer tells what a file holds by the ending of its name, so
  /// the kept file is given the one of its [format].
  File? audioFor(String editionId, String fileId, String format) {
    final file = fileFor(editionId, fileId);
    final ending = format.toLowerCase();
    if (file == null || !_ending.hasMatch(ending) || file.path.endsWith('.$ending')) return file;
    try {
      return file.renameSync('${_fileOf(editionId, fileId).path}.$ending');
    } on FileSystemException {
      return file;
    }
  }

  /// Keeps a book, or carries on keeping it. Returns when it is done or has stopped; why it
  /// stopped is in [errors].
  Future<void> download(WorkDetail work, String editionId) =>
      work.editions.firstWhere((e) => e.id == editionId).kind == 'ebook'
      ? _keep(editionId, {'work': work.json}, (fetch) => _partsOfBook(editionId, fetch))
      : _keep(editionId, {'work': work.json}, (_) async => _filesOf(editionId, work));

  Future<void> downloadEpisode(EpisodeDetail episode) =>
      _keep(episode.episode.id, {'episode': episode.json}, (_) async => _filesOf(episode.episode.id, null));

  /// An ebook is kept as the parts the reader asks the server for, so that it is read the
  /// same way with a connection and without.
  Future<List<_Wanted>> _partsOfBook(String editionId, Future<File> Function(_Wanted) fetch) async {
    final id = safeId(editionId);
    // Without it, a book first opened with no connection would start at the beginning.
    await onBook?.call(id);
    final outline = BookOutline.fromJson(
      jsonDecode(await (await fetch(outlinePart(id))).readAsString()) as Map<String, dynamic>,
    );
    final parts = [outlinePart(id)];
    if (outline.format == 'pdf') parts.add(filePart(id));
    for (var page = 1; page <= outline.pages && outline.format == 'comic'; page++) {
      parts.add(pagePart(id, page));
    }
    final pictures = <String>{};
    for (final chapter in outline.chapters) {
      final part = resourcePart(id, chapter.path);
      parts.add(part);
      final file = await fetch(part);
      if (file.lengthSync() > longestChapter) continue;
      try {
        pictures.addAll((await readChapter(await file.readAsBytes(), chapter.path)).images);
      } on FormatException {
        // The reader will not show this chapter either.
      }
    }
    for (final path in pictures) {
      final part = resourcePart(id, path);
      try {
        await fetch(part);
        parts.add(part);
      } on ApiException catch (error) {
        // A picture the book names and does not hold, or holds damaged, is shown as missing,
        // as it is online.
        if (error.status != 404 && error.code != 'unreadable_book') rethrow;
      }
    }
    return parts;
  }

  /// Carries on a download that stopped.
  Future<void> resume(Download kept) =>
      kept.work == null ? downloadEpisode(kept.episode!) : download(kept.work!, kept.editionId);

  Future<void> _keep(String editionId, Map<String, dynamic> entry, _Listing list) async {
    if (_closed || _running.containsKey(editionId)) return;
    final running = (stop: Completer<void>(), done: Completer<void>());
    _running[editionId] = running;
    errors.remove(editionId);
    try {
      final manifest = _manifest.read();
      manifest[editionId] = entry;
      _manifest.write(manifest);
      notifyListeners();
      Future<File> fetch(_Wanted file) async {
        if (running.stop.isCompleted) throw _Cancelled();
        if (fileFor(editionId, file.id) == null) await _fetch(editionId, file, running.stop.future);
        return fileFor(editionId, file.id)!;
      }

      final files = await list(fetch);
      for (final file in files) {
        await fetch(file);
      }
      _manifest.write(
        _manifest.read()
          ..[editionId] = {
            ...entry,
            'parts': [for (final file in files) file.id],
          },
      );
    } on _Cancelled {
      // Asked for.
    } on ApiException catch (error) {
      errors[editionId] = error.status == 403 ? 'Your account may not download files.' : error.message;
    } on Unreachable catch (error) {
      errors[editionId] = error.message;
    } on FileSystemException {
      errors[editionId] = 'The file could not be written. The phone may be out of space.';
    } on Exception {
      errors[editionId] = 'The download stopped. Resume it to carry on.';
    } finally {
      _running.remove(editionId);
      running.done.complete();
      notifyListeners();
    }
  }

  /// Asks, unless told to stop first.
  Future<http.StreamedResponse> _ask(_Wanted file, Map<String, String>? headers, Future<void> stop) {
    var stopped = false;
    final answer = api.open('GET', file.path, query: file.query, headers: headers);
    return Future.any([
      answer.then((response) {
        // Nobody is waiting for it any more.
        if (stopped) unawaited(response.stream.listen(null).cancel());
        return response;
      }),
      stop.then((_) {
        stopped = true;
        throw _Cancelled();
      }),
    ]);
  }

  /// The body of an answer that is not the file.
  Future<String> _refusal(http.StreamedResponse response) async {
    try {
      return await response.stream.bytesToString().timeout(const Duration(seconds: 20));
    } on Exception {
      throw Unreachable('The connection was lost while the server was answering.');
    }
  }

  Future<void> _fetch(String editionId, _Wanted file, Future<void> stop) async {
    final target = _fileOf(editionId, file.id);
    final part = File('${target.path}.part');
    final tag = File('${target.path}.etag');
    target.parent.createSync(recursive: true);
    for (var attempt = 0; attempt < 2; attempt++) {
      var have = part.existsSync() ? part.lengthSync() : 0;
      // Without the tag it can't be told whether the file changed on the server.
      if (!tag.existsSync()) have = 0;
      // As it is on the server: a compressed answer can't be measured or carried on.
      final response = await _ask(file, {
        'accept-encoding': 'identity',
        if (have > 0) ...{'range': 'bytes=$have-', 'if-range': tag.readAsStringSync()},
      }, stop);
      if (response.statusCode == 416 && have > 0) {
        // Longer than the file is now: start again.
        await _refusal(response);
        part.deleteSync();
        continue;
      }
      if (response.statusCode != 200 && response.statusCode != 206) {
        throw errorFrom(response.statusCode, await _refusal(response));
      }
      final resumed = response.statusCode == 206;
      final etag = response.headers['etag'];
      if (etag != null) tag.writeAsStringSync(etag);
      final range = response.headers['content-range'];
      final total = resumed && range != null ? int.tryParse(range.split('/').last) : response.contentLength;
      final sink = part.openWrite(mode: resumed ? FileMode.append : FileMode.write);
      var shown = DateTime.now();
      try {
        await for (final chunk in _until(response.stream.timeout(const Duration(seconds: 30)), stop)) {
          sink.add(chunk);
          // Waiting for the disk keeps a fast network from filling memory.
          await sink.flush();
          if (DateTime.now().difference(shown) > const Duration(milliseconds: 500)) {
            shown = DateTime.now();
            notifyListeners();
          }
        }
      } on _Cancelled {
        rethrow;
      } on FileSystemException {
        rethrow;
      } on Exception {
        throw Unreachable('The download broke off. Resume it to carry on.');
      } finally {
        await sink.close();
      }
      if (total != null && part.lengthSync() != total) {
        throw Unreachable('The download broke off. Resume it to carry on.');
      }
      part.renameSync(target.path);
      if (tag.existsSync()) tag.deleteSync();
      return;
    }
    throw Unreachable('The file changed while it was being fetched. Try again.');
  }

  void cancel(String editionId) {
    final stop = _running[editionId]?.stop;
    if (stop != null && !stop.isCompleted) stop.complete();
  }

  /// Stops every download, and returns once none will write again.
  Future<void> close() async {
    _closed = true;
    final waiting = [for (final running in _running.values) running.done.future];
    _running.keys.toList().forEach(cancel);
    await Future.wait(waiting);
  }

  Future<void> remove(String editionId) async {
    cancel(editionId);
    // Let the download let go of its file first.
    while (_running.containsKey(editionId)) {
      await Future<void>.delayed(const Duration(milliseconds: 20));
    }
    final manifest = _manifest.read()..remove(editionId);
    _manifest.write(manifest);
    final folder = Directory('${directory.path}/books/${safeId(editionId)}');
    if (folder.existsSync()) folder.deleteSync(recursive: true);
    errors.remove(editionId);
    notifyListeners();
  }

  Future<void> removeAll() async {
    for (final id in _manifest.read().keys.toList()) {
      await remove(id);
    }
  }

  /// Removes what the account may no longer keep: everything once it may not download, and
  /// books it can no longer see (docs/decisions/0017-offline-copies.md). Returns the titles
  /// removed. Without a connection nothing can be known, so nothing is.
  Future<List<String>> checkAccess() async {
    final removed = <String>[];
    try {
      final me = Me.fromJson(await api.get('/auth/me') as Map<String, dynamic>);
      for (final download in all()) {
        var keep = me.canDownload;
        if (keep) {
          try {
            if (download.work case final kept?) {
              final work = WorkDetail.fromJson(await api.get('/works/${kept.id}') as Map<String, dynamic>);
              keep = work.editions.any((e) => e.id == download.editionId);
            } else {
              await api.get('/episodes/${download.editionId}');
            }
          } on ApiException catch (error) {
            if (error.status != 404) rethrow;
            keep = false;
          }
        }
        if (!keep) {
          removed.add(download.title);
          await remove(download.editionId);
        }
      }
    } on ApiException {
      // Asked again next time.
    } on Unreachable {
      // Likewise.
    }
    return removed;
  }
}
