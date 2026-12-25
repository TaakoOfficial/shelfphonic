/// What the server says about an ebook, and where its parts are read from: the copy kept on
/// the phone if there is one, and otherwise the server. Nothing in a book chooses an address:
/// its paths are only ever sent to the server as the name of a part.
library;

import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:crypto/crypto.dart';

import '../api/client.dart';
import '../api/errors.dart';

class BookOutline {
  BookOutline.fromJson(Map<String, dynamic> json)
    : format = json['format'] as String,
      chapters = [
        for (final chapter in json['chapters'] as List)
          (path: (chapter as Map)['path'] as String, size: chapter['size'] as int),
      ],
      contents = [
        for (final heading in json['contents'] as List)
          (
            title: (heading as Map)['title'] as String,
            chapter: heading['chapter'] as int,
            anchor: heading['anchor'] as String?,
            depth: heading['depth'] as int,
          ),
      ],
      pages = json['pages'] as int,
      rightToLeft = json['right_to_left'] as bool;

  /// `epub`, `pdf` or `comic`.
  final String format;
  final List<({String path, int size})> chapters;
  final List<({String title, int chapter, String? anchor, int depth})> contents;
  final int pages;
  final bool rightToLeft;

  List<int> get sizes => [for (final chapter in chapters) chapter.size];
}

/// One part of a book: the name it is kept under, and where the server gives it.
typedef BookPart = ({String id, String path, Map<String, String>? query});

BookPart outlinePart(String editionId) => (id: 'book', path: '/editions/$editionId/book', query: null);

BookPart resourcePart(String editionId, String path) => (
  id: 'r-${sha1.convert(utf8.encode(path))}',
  path: '/editions/$editionId/book/resource',
  query: {'path': path},
);

BookPart pagePart(String editionId, int page) =>
    (id: 'p-$page', path: '/editions/$editionId/book/pages/$page', query: null);

BookPart filePart(String editionId) => (id: 'file', path: '/editions/$editionId/book/file', query: null);

class BookSource {
  BookSource({required this.api, required this.editionId, required this.kept});
  final ApiClient api;
  final String editionId;

  /// The part as kept on the phone, or null.
  final File? Function(String partId) kept;

  Future<List<int>> _bytes(BookPart part) async {
    final file = kept(part.id);
    return file != null ? file.readAsBytes() : api.bytes(part.path, part.query);
  }

  Future<BookOutline> outline() async => BookOutline.fromJson(
    jsonDecode(utf8.decode(await _bytes(outlinePart(editionId)))) as Map<String, dynamic>,
  );

  Future<List<int>> resource(String path) => _bytes(resourcePart(editionId, path));

  Future<Uint8List> picture(String path) async => Uint8List.fromList(await resource(path));

  Future<Uint8List> page(int number) async => Uint8List.fromList(await _bytes(pagePart(editionId, number)));

  /// The whole file, for a PDF: the kept copy, or one put in [scratch] for as long as it is
  /// being read.
  Future<File> file(File scratch) async {
    final part = filePart(editionId);
    final here = kept(part.id);
    if (here != null) return here;
    // Written as it arrives: a large book must neither fill memory nor be given up on
    // because the whole of it takes a while.
    final response = await api.open('GET', part.path);
    if (response.statusCode != 200) {
      throw errorFrom(response.statusCode, await response.stream.bytesToString());
    }
    scratch.parent.createSync(recursive: true);
    final sink = scratch.openWrite();
    try {
      await sink.addStream(response.stream.timeout(const Duration(seconds: 30)));
    } on FileSystemException {
      rethrow;
    } on Exception {
      throw Unreachable('The connection was lost while the book was arriving.');
    } finally {
      await sink.close();
    }
    return scratch;
  }
}
