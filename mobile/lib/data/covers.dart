import 'dart:io';

import '../api/client.dart';
import '../api/errors.dart';
import '../api/models.dart';

/// Covers need the account's token, so they are fetched here and kept as files. That also
/// gives the lock screen and books kept on the phone a picture without a connection.
class Covers {
  Covers({required this.api, required this.directory});
  final ApiClient api;
  final Directory directory;
  final Map<String, Future<File?>> _loading = {};

  /// Null for a book without a cover, or one that can't be fetched now.
  Future<File?> file(WorkSummary work) => _file('works', work.id, work.coverVersion);

  Future<File?> podcast(String id, String? version) => _file('podcasts', id, version);

  Future<File?> _file(String kind, String id, String? version) {
    if (version == null || !RegExp(r'^[A-Za-z0-9_-]{1,100}$').hasMatch(version)) return Future.value();
    final target = File('${directory.path}/${safeId(id)}-$version.jpg');
    if (target.existsSync()) return Future.value(target);
    // A block, not an arrow: `remove` returns this very future, which would then wait on itself.
    return _loading[target.path] ??= _fetch('/$kind/$id/cover', version, target).whenComplete(() {
      _loading.remove(target.path);
    });
  }

  Future<File?> _fetch(String path, String version, File target) async {
    try {
      final bytes = await api.bytes(path, {'v': version});
      directory.createSync(recursive: true);
      final next = File('${target.path}.new')..writeAsBytesSync(bytes);
      return next.renameSync(target.path);
    } on ApiException {
      return null;
    } on Unreachable {
      return null;
    } on FileSystemException {
      return null;
    }
  }
}
