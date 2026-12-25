/// Books kept on the phone, for accounts allowed to download. A download can stop and
/// carry on: each file is written to a `.part` file and the rest is asked for by byte range.
library;

import 'dart:async';
import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:http/http.dart' as http;

import '../api/client.dart';
import '../api/errors.dart';
import '../api/models.dart';
import '../data/json_file.dart';

class Download {
  Download({required this.work, required this.editionId, required this.complete, required this.received});
  final WorkDetail work;
  final String editionId;
  final bool complete;

  /// Bytes on the phone, of [size].
  final int received;

  Edition get edition => work.editions.firstWhere((e) => e.id == editionId);
  int get size => edition.tracks.fold(0, (sum, file) => sum + file.size);
}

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
  Downloads({required this.api, required this.directory})
    : _manifest = JsonFile(File('${directory.path}/downloads.json'));

  final ApiClient api;
  final Directory directory;
  final JsonFile _manifest;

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
    final work = WorkDetail.fromJson(entry['work'] as Map<String, dynamic>);
    var complete = true;
    var received = 0;
    for (final file in work.editions.firstWhere((e) => e.id == editionId).tracks) {
      final done = _fileOf(editionId, file.id);
      if (done.existsSync()) {
        received += done.lengthSync();
      } else {
        complete = false;
        final part = File('${done.path}.part');
        if (part.existsSync()) received += part.lengthSync();
      }
    }
    return Download(work: work, editionId: editionId, complete: complete, received: received);
  }

  List<Download> all() => [for (final id in _manifest.read().keys) find(id)!];

  /// The file of a kept book, or null if it is not all here.
  File? fileFor(String editionId, String fileId) {
    final file = _fileOf(editionId, fileId);
    return file.existsSync() ? file : null;
  }

  /// Keeps a book, or carries on keeping it. Returns when it is done or has stopped; why it
  /// stopped is in [errors].
  Future<void> download(WorkDetail work, String editionId) async {
    if (_closed || _running.containsKey(editionId)) return;
    final running = (stop: Completer<void>(), done: Completer<void>());
    _running[editionId] = running;
    errors.remove(editionId);
    try {
      final manifest = _manifest.read();
      manifest[editionId] = {'work': work.json};
      _manifest.write(manifest);
      notifyListeners();
      for (final file in work.editions.firstWhere((e) => e.id == editionId).tracks) {
        if (running.stop.isCompleted) throw _Cancelled();
        if (fileFor(editionId, file.id) == null) await _fetch(editionId, file, running.stop.future);
      }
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
  Future<http.StreamedResponse> _ask(String fileId, Map<String, String>? headers, Future<void> stop) {
    var stopped = false;
    final answer = api.open('GET', '/files/$fileId/content', headers: headers);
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

  Future<void> _fetch(String editionId, MediaFile file, Future<void> stop) async {
    final target = _fileOf(editionId, file.id);
    final part = File('${target.path}.part');
    final tag = File('${target.path}.etag');
    target.parent.createSync(recursive: true);
    for (var attempt = 0; attempt < 2; attempt++) {
      var have = part.existsSync() ? part.lengthSync() : 0;
      // Without the tag it can't be told whether the file changed on the server.
      if (!tag.existsSync()) have = 0;
      final response = await _ask(
        file.id,
        have > 0 ? {'range': 'bytes=$have-', 'if-range': tag.readAsStringSync()} : null,
        stop,
      );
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
            final work = WorkDetail.fromJson(
              await api.get('/works/${download.work.id}') as Map<String, dynamic>,
            );
            keep = work.editions.any((e) => e.id == download.editionId);
          } on ApiException catch (error) {
            if (error.status != 404) rethrow;
            keep = false;
          }
        }
        if (!keep) {
          removed.add(download.work.summary.title);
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
