import 'dart:convert';
import 'dart:io';

/// A JSON object kept in a file. A write replaces the whole file at once, so that being
/// killed half way leaves the old one. Reads and writes are synchronous: the files are
/// small, and nothing can then come between reading and writing.
class JsonFile {
  JsonFile(this.file);
  final File file;

  Map<String, dynamic> read() {
    try {
      return jsonDecode(file.readAsStringSync()) as Map<String, dynamic>;
    } on FileSystemException {
      return {};
    } on FormatException {
      return {};
    } on TypeError {
      return {};
    }
  }

  void write(Map<String, dynamic> value) {
    file.parent.createSync(recursive: true);
    final next = File('${file.path}.new')..writeAsStringSync(jsonEncode(value), flush: true);
    next.renameSync(file.path);
  }
}
