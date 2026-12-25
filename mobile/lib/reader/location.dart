/// Places in a book, as the web reader writes them (docs/decisions/0010-reading.md and
/// web/src/lib/reader/position.ts), so that either can carry on where the other stopped.
library;

/// Where to open an EPUB: the chapter, and either the character in it or how far into it.
typedef EpubTarget = ({int chapter, int offset, double? within});

/// An EPUB location is `chapter:offset`. One taken from KOReader is an estimate,
/// `chapter:~fraction` or `~fraction`.
EpubTarget epubTarget(String? location, List<int> sizes) {
  final estimate = RegExp(r'^(?:(\d+):)?~(\d+(?:\.\d+)?)$').firstMatch(location ?? '');
  if (estimate == null) {
    final exact = RegExp(r'^(\d+):(\d+)$').firstMatch(location ?? '');
    return (
      chapter: int.tryParse(exact?[1] ?? '') ?? 0,
      offset: int.tryParse(exact?[2] ?? '') ?? 0,
      within: null,
    );
  }
  final guess = epubAt(sizes, double.parse(estimate[2]!));
  final chapter = int.tryParse(estimate[1] ?? '') ?? guess.chapter;
  // An estimate that falls outside the known chapter is held at its nearer end.
  final within = chapter == guess.chapter
      ? guess.within
      : chapter > guess.chapter
      ? 0.0
      : 0.999;
  return (chapter: chapter, offset: 0, within: within.clamp(0, 0.999).toDouble());
}

/// How much of the book is read with a chapter shown [within] it, from 0 to 1.
double epubFraction(List<int> sizes, int chapter, double within) {
  final total = sizes.fold(0, (sum, size) => sum + size);
  if (total == 0 || chapter < 0 || chapter >= sizes.length) return 0;
  final before = sizes.take(chapter).fold(0, (sum, size) => sum + size);
  // The end of the last chapter is exactly the end.
  if (chapter == sizes.length - 1 && within >= 1) return 1;
  return ((before + sizes[chapter] * within) / total).clamp(0, 1).toDouble();
}

/// The chapter and the point in it that lie this far into the book.
({int chapter, double within}) epubAt(List<int> sizes, double fraction) {
  var left = fraction.clamp(0, 1) * sizes.fold(0, (sum, size) => sum + size);
  for (final (chapter, size) in sizes.indexed) {
    if (left < size || chapter == sizes.length - 1) {
      return (chapter: chapter, within: size == 0 ? 0 : (left / size).clamp(0, 1).toDouble());
    }
    left -= size;
  }
  return (chapter: 0, within: 0);
}

/// A link inside a book, resolved against the file it is in. Null for anything that leads
/// outside the book.
({String path, String anchor})? resolvePath(String from, String href) {
  final link = href.trim();
  if (RegExp(r'^[a-z][a-z0-9+.-]*:', caseSensitive: false).hasMatch(link) ||
      RegExp(r'^[/\\]{2}').hasMatch(link) ||
      link.contains(r'\')) {
    return null;
  }
  try {
    final base = Uri.parse('http://book.invalid/${from.split('/').map(Uri.encodeComponent).join('/')}');
    final url = base.resolve(link);
    if (url.host != 'book.invalid' || url.path.length < 2) return null;
    return (path: Uri.decodeComponent(url.path.substring(1)), anchor: Uri.decodeComponent(url.fragment));
  } on FormatException {
    return null;
  } on ArgumentError {
    return null;
  }
}
