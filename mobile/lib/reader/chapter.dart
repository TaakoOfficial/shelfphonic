/// A chapter of an EPUB is a hostile web page. It is never shown as one: it is read as data,
/// and what it says is drawn by the app from the few elements named here. No script, style
/// sheet or font in it is run or loaded, and nothing in it leads outside the book.
///
/// Offsets count the characters of the text the web reader keeps
/// (web/src/lib/reader/sanitize.ts), so that a place means the same in both.
library;

import 'package:html/dom.dart' as dom;
import 'package:html/parser.dart' as html;
import 'package:xml/xml.dart';

import 'location.dart';

/// The most one chapter may hold.
const longestChapter = 4 * 1024 * 1024;
const _mostPictures = 500;
const _mostDepth = 100;
const _mostNodes = 200000;

/// Dropped with everything inside. Other unknown elements keep their contents.
const _dropped = {
  'applet', 'audio', 'base', 'button', 'canvas', 'embed', 'form', 'frame', 'frameset', 'head', 'iframe',
  'input', 'link', 'meta', 'noscript', 'object', 'script', 'select', 'style', 'template', 'textarea',
  'title', 'video', //
};

/// Elements that begin and end a block of text.
const _blocks = {
  'address', 'article', 'aside', 'blockquote', 'body', 'br', 'caption', 'center', 'dd', 'del', 'div', 'dl',
  'dt', 'figcaption', 'figure', 'footer', 'h1', 'h2', 'h3', 'h4', 'h5', 'h6', 'header', 'hr', 'ins', 'li',
  'main', 'nav', 'ol', 'p', 'pre', 'section', 'table', 'tbody', 'tfoot', 'thead', 'tr', 'ul', //
};

class Run {
  Run(this.text, {this.bold = false, this.italic = false, this.mono = false, this.link});
  final String text;
  final bool bold;
  final bool italic;
  final bool mono;

  /// Where in the book this leads.
  final ({String path, String anchor})? link;
}

class Block {
  Block({
    required this.offset,
    this.runs = const [],
    this.image,
    this.alt = '',
    this.rule = false,
    this.heading = 0,
    this.indent = 0,
    this.marker,
    this.preformatted = false,
    this.anchors = const {},
  });

  /// How many characters of the chapter come before it.
  final int offset;
  final List<Run> runs;

  /// The path of a picture inside the book.
  final String? image;
  final String alt;
  final bool rule;

  /// 1 to 6 for a heading, 0 for anything else.
  final int heading;
  final int indent;

  /// The bullet or number of a list entry.
  final String? marker;
  final bool preformatted;

  /// The ids that lead here.
  final Set<String> anchors;

  String get text => runs.map((run) => run.text).join();
}

class Chapter {
  Chapter(this.blocks, this.length);
  final List<Block> blocks;

  /// Characters in the whole chapter.
  final int length;

  Iterable<String> get images => [for (final block in blocks) ?block.image];

  /// The block that holds the character at [offset].
  int blockAt(int offset) {
    var found = 0;
    for (final (i, block) in blocks.indexed) {
      if (block.offset > offset) break;
      found = i;
    }
    return found;
  }

  int? blockOf(String anchor) {
    final at = blocks.indexWhere((block) => block.anchors.contains(anchor));
    return at < 0 ? null : at;
  }
}

/// An element or a run of text, from whichever parser could read the chapter.
class _Node {
  _Node(this.name, [this.text = '']);

  /// Null for text.
  final String? name;
  final String text;
  final Map<String, String> attributes = {};
  final List<_Node> children = [];
}

class _Budget {
  int nodes = 0;
  bool take(int depth) => ++nodes <= _mostNodes && depth <= _mostDepth;
}

void _fromXml(XmlNode from, _Node to, int depth, _Budget budget) {
  for (final child in from.children) {
    if (child is XmlText || child is XmlCDATA) {
      if (!budget.take(depth)) return;
      to.children.add(_Node(null, child.value!));
    } else if (child is XmlElement) {
      if (!budget.take(depth)) return;
      final node = _Node(child.name.local.toLowerCase());
      for (final attribute in child.attributes) {
        node.attributes[attribute.name.local.toLowerCase()] = attribute.value;
      }
      to.children.add(node);
      _fromXml(child, node, depth + 1, budget);
    }
  }
}

void _fromHtml(dom.Node from, _Node to, int depth, _Budget budget) {
  for (final child in from.nodes) {
    if (child is dom.Text) {
      if (!budget.take(depth)) return;
      to.children.add(_Node(null, child.data));
    } else if (child is dom.Element) {
      if (!budget.take(depth)) return;
      final node = _Node((child.localName ?? '').toLowerCase());
      for (final attribute in child.attributes.entries) {
        node.attributes['${attribute.key}'.split(':').last.toLowerCase()] = attribute.value;
      }
      to.children.add(node);
      _fromHtml(child, node, depth + 1, budget);
    }
  }
}

_Node _read(String source) {
  final text = source.replaceAll('\r\n', '\n').replaceFirst('\uFEFF', '');
  final body = _Node('body');
  try {
    final document = XmlDocument.parse(text, entityMapping: const XmlDefaultEntityMapping.html5());
    final found =
        document.descendants.whereType<XmlElement>().where((e) => e.name.local == 'body').firstOrNull ??
        document.rootElement;
    _fromXml(found, body, 0, _Budget());
  } on XmlException {
    // Many books are not quite well-formed. This parser runs nothing either.
    final parsed = html.parse(text).body;
    if (parsed != null) _fromHtml(parsed, body, 0, _Budget());
  } on StateError {
    // No element at all.
  }
  return body;
}

typedef _Style = ({
  bool bold,
  bool italic,
  bool mono,
  bool preformatted,
  int heading,
  int indent,
  ({String path, String anchor})? link,
});

class _Builder {
  _Builder(this.path);
  final String path;

  final blocks = <Block>[];
  var offset = 0;
  var _runs = <Run>[];
  var _anchors = <String>{};
  var _start = 0;
  var _heading = 0;
  var _indent = 0;
  var _preformatted = false;
  String? _marker;
  var _pictures = 0;

  void finish() {
    while (_runs.isNotEmpty && !_preformatted && _runs.last.text.endsWith(' ')) {
      final last = _runs.removeLast();
      final text = last.text.substring(0, last.text.length - 1);
      if (text.isNotEmpty) {
        _runs.add(Run(text, bold: last.bold, italic: last.italic, mono: last.mono, link: last.link));
        break;
      }
    }
    if (_runs.any((run) => run.text.trim().isNotEmpty)) {
      blocks.add(
        Block(
          offset: _start,
          runs: _runs,
          heading: _heading,
          indent: _indent,
          marker: _marker,
          preformatted: _preformatted,
          anchors: _anchors,
        ),
      );
      _anchors = {};
      _marker = null;
    }
    _runs = [];
  }

  void _text(String raw, _Style style) {
    final before = offset;
    offset += raw.length;
    var text = raw;
    var skipped = 0;
    if (!style.preformatted) {
      text = raw.replaceAll(RegExp(r'[ \t\n\r\f]+'), ' ');
      if (text.startsWith(' ') && (_runs.isEmpty || _runs.last.text.endsWith(' '))) {
        text = text.substring(1);
        skipped = raw.length - raw.replaceFirst(RegExp(r'^[ \t\n\r\f]+'), '').length;
      }
    }
    if (text.isEmpty) return;
    if (_runs.isEmpty) {
      _start = before + skipped;
      _heading = style.heading;
      _indent = style.indent;
      _preformatted = style.preformatted;
    }
    _runs.add(Run(text, bold: style.bold, italic: style.italic, mono: style.mono, link: style.link));
  }

  void _picture(String? href, String alt) {
    if (href == null || ++_pictures > _mostPictures) return;
    final found = resolvePath(path, href);
    if (found == null) return;
    finish();
    blocks.add(Block(offset: offset, image: found.path, alt: alt, indent: _indent, anchors: _anchors));
    _anchors = {};
  }

  /// Covers are often a drawing that only holds a picture.
  void _drawing(_Node node) {
    for (final child in node.children) {
      if (child.name == 'image') _picture(child.attributes['href'], '');
      if (child.name != null) _drawing(child);
    }
  }

  void walk(_Node node, _Style style) {
    var number = int.tryParse(node.attributes['start'] ?? '') ?? 1;
    for (final child in node.children) {
      final name = child.name;
      if (name == null) {
        _text(child.text, style);
        continue;
      }
      if (name == 'svg') {
        _drawing(child);
        continue;
      }
      if (_dropped.contains(name)) continue;
      final block = _blocks.contains(name);
      if (block) finish();
      final id = child.attributes['id'] ?? (name == 'a' ? child.attributes['name'] : null);
      if (id != null) _anchors.add(id);
      if (name == 'img') {
        _picture(child.attributes['src'], child.attributes['alt'] ?? '');
        continue;
      }
      if (name == 'hr') {
        blocks.add(Block(offset: offset, rule: true, anchors: _anchors));
        _anchors = {};
        continue;
      }
      if (name == 'li') _marker = node.name == 'ol' ? '${number++}.' : '•';
      if ((name == 'td' || name == 'th') && _runs.isNotEmpty) {
        // Between cells, and not a character of the book.
        _runs.add(Run('  '));
      }
      final level = name.length == 2 && name[0] == 'h' ? int.tryParse(name[1]) : null;
      final href = name == 'a' ? child.attributes['href'] : null;
      walk(child, (
        bold: style.bold || const {'b', 'strong', 'th', 'dt'}.contains(name) || level != null,
        italic: style.italic || const {'i', 'em', 'cite', 'dfn', 'var'}.contains(name),
        mono: style.mono || const {'code', 'kbd', 'samp', 'pre'}.contains(name),
        preformatted: style.preformatted || name == 'pre',
        heading: level ?? style.heading,
        indent: style.indent + (const {'blockquote', 'ul', 'ol', 'dd'}.contains(name) ? 1 : 0),
        link: href == null ? style.link : resolvePath(path, href),
      ));
      if (block) finish();
    }
  }
}

/// Reads the chapter at [path] in the book.
Chapter parseChapter(String source, String path) {
  final builder = _Builder(path)
    ..walk(_read(source), (
      bold: false,
      italic: false,
      mono: false,
      preformatted: false,
      heading: 0,
      indent: 0,
      link: null,
    ))
    ..finish();
  return Chapter(builder.blocks, builder.offset);
}
