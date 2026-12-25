import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:shelfphonic/api/models.dart' hide Chapter;
import 'package:shelfphonic/data/json_file.dart';
import 'package:shelfphonic/downloads/downloads.dart';
import 'package:shelfphonic/reader/book.dart';
import 'package:shelfphonic/reader/chapter.dart';
import 'package:shelfphonic/reader/location.dart';
import 'package:shelfphonic/reader/reading_sync.dart';

import 'support.dart';

String page(String body, [String head = '']) =>
    '<?xml version="1.0"?><html xmlns="http://www.w3.org/1999/xhtml" '
    'xmlns:xlink="http://www.w3.org/1999/xlink"><head><title>T</title>$head</head>'
    '<body>$body</body></html>';

void main() {
  test('a chapter becomes blocks, and offsets count its characters as the web reader does', () {
    final chapter = parseChapter(
      page('<h1 id="top">One</h1>\n<p>Two <em>three</em>&nbsp;four.</p><ul><li>five</li></ul>'),
      'text/1.xhtml',
    );
    expect(chapter.blocks.map((b) => b.text), ['One', 'Two three\u00a0four.', 'five']);
    expect(chapter.blocks.first.heading, 1);
    expect(chapter.blocks[1].runs[1].italic, isTrue);
    expect(chapter.blocks[2].marker, '•');
    // "One", a line break, "Two three four.", then "five".
    expect(chapter.blocks.map((b) => b.offset), [0, 4, 19]);
    expect(chapter.length, 23);
    expect((chapter.blockAt(0), chapter.blockAt(5), chapter.blockAt(999)), (0, 1, 2));
    expect(chapter.blockOf('top'), 0);
  });

  test('nothing in a chapter runs, loads from elsewhere or leads outside the book', () {
    final chapter = parseChapter(
      page(
        '<script>steal()</script><style>p{background:url(http://evil/x)}</style>'
            '<iframe src="http://evil/"></iframe><form><input/></form>'
            '<img src="http://evil/beacon.png"/><img src="//evil/beacon.png"/>'
            '<img src="data:image/png;base64,AAAA"/><img src="file:///etc/passwd"/>'
            '<img src="../images/a.png" alt="A"/>'
            '<svg><image xlink:href="../images/cover.jpg"/><image href="https://evil/y"/></svg>'
            '<p onclick="steal()"><a href="javascript:steal()">bad</a> '
            '<a href="https://evil/">away</a> <a href="2.xhtml#here">on</a></p>',
        '<link rel="stylesheet" href="http://evil/s.css"/>',
      ),
      'text/1.xhtml',
    );
    expect(chapter.images, ['images/a.png', 'images/cover.jpg']);
    final words = chapter.blocks.last;
    expect(words.text, 'bad away on');
    expect([for (final run in words.runs) ?run.link], [(path: 'text/2.xhtml', anchor: 'here')]);
    expect(chapter.blocks.map((b) => b.text).join(), isNot(contains('steal')));
  });

  test('a chapter that is not well-formed is still read, and as inertly', () {
    final chapter = parseChapter(
      '<html><body><p>One<br><p>Two<script>x()</script><img src="a.png">',
      'c.html',
    );
    expect(chapter.blocks.map((b) => b.text).where((t) => t.isNotEmpty), ['One', 'Two']);
    expect(chapter.images, ['a.png']);
  });

  test('a chapter has a limit on pictures and depth', () {
    expect(parseChapter(page('<img src="a.png"/>' * 600), 'c.xhtml').images, hasLength(500));
    final deep = page('${'<div>' * 5000}bottom${'</div>' * 5000}');
    expect(parseChapter(deep, 'c.xhtml').blocks, isEmpty);
  });

  test('places are read as the web reader writes them', () {
    const sizes = [100, 300];
    expect(epubTarget('1:25', sizes), (chapter: 1, offset: 25, within: null));
    expect(epubTarget(null, sizes), (chapter: 0, offset: 0, within: null));
    expect(epubTarget('~0.5', sizes).chapter, 1);
    expect(epubTarget('~0.5', sizes).within, closeTo(1 / 3, 0.001));
    expect(epubTarget('0:~0.5', sizes).within, 0.999);
    expect(epubFraction(sizes, 1, 0.5), 0.625);
    expect(epubFraction(sizes, 1, 1), 1);
    expect(resolvePath('a/b.xhtml', '../c%20d.xhtml#e'), (path: 'c d.xhtml', anchor: 'e'));
    expect(resolvePath('a/b.xhtml', '../../../etc'), (path: 'etc', anchor: ''));
    expect(resolvePath('a/b.xhtml', 'HTTP:x'), isNull);
    expect(resolvePath('a/b.xhtml', r'\\evil\x'), isNull);
  });

  group('with a server', () {
    late Directory folder;
    late StandIn server;
    final reports = <Map<String, dynamic>>[];
    Map<String, dynamic>? held;

    final outline = {
      'format': 'epub',
      'chapters': [
        {'path': 'text/1.xhtml', 'size': 10},
      ],
      'contents': <Object>[],
      'pages': 0,
      'right_to_left': false,
    };

    Map<String, dynamic> ebook() {
      final json = workJson(files: 0, chapters: []);
      final edition = (json['editions'] as List).single as Map<String, dynamic>;
      edition['kind'] = 'ebook';
      edition['files'] = [
        {'id': 'f9', 'name': 'a.epub', 'format': 'epub', 'size': 100, 'duration_ms': null},
      ];
      return json;
    }

    setUp(() {
      folder = temporary();
      reports.clear();
      held = null;
      server = StandIn((request) {
        final path = request.url.path.replaceFirst('/api/v1', '');
        if (path == '/editions/e1/book') return json(outline);
        if (path == '/editions/e1/book/resource') {
          return switch (request.url.queryParameters['path']) {
            'text/1.xhtml' => http.Response(
              page('<p>Words.</p><img src="../a.png"/><img src="../gone.png"/>'),
              200,
            ),
            'a.png' => http.Response.bytes([1, 2, 3], 200),
            _ => failure(404, 'not_found'),
          };
        }
        if (path == '/editions/e1/reading') {
          if (request.method == 'GET') return json(held);
          final body = jsonDecode(request.body) as Map<String, dynamic>;
          reports.add(body);
          held = {
            'location': body['location'],
            'fraction': body['fraction'],
            'finished': false,
            'updated_at': 5,
          };
          return json(held);
        }
        return failure(404, 'not_found');
      });
    });

    tearDown(() => folder.deleteSync(recursive: true));

    test('a downloaded ebook holds its chapters and pictures and is read without a connection', () async {
      final api = apiFor(server);
      final downloads = Downloads(api: api, directory: folder);
      await downloads.download(WorkDetail.fromJson(ebook()), 'e1');
      expect(downloads.errors, isEmpty);
      expect(downloads.find('e1')!.complete, isTrue);

      server.offline = true;
      final source = BookSource(api: api, editionId: 'e1', kept: (part) => downloads.fileFor('e1', part));
      expect((await source.outline()).chapters.single.path, 'text/1.xhtml');
      expect(utf8.decode(await source.resource('text/1.xhtml')), contains('Words.'));
      expect(await source.resource('a.png'), [1, 2, 3]);
    });

    test('a place read offline is sent later with its age', () async {
      var now = DateTime(2030);
      final reading = ReadingSync(
        api: apiFor(server, now: () => now),
        file: JsonFile(File('${folder.path}/reading.json')),
        now: () => now,
      );
      server.offline = true;
      await reading.record('e1', '0:7', 0.5);
      expect(reading.pendingCount, 1);
      expect((await reading.latest('e1'))!.location, '0:7');

      server.offline = false;
      now = now.add(const Duration(minutes: 1));
      await reading.flush();
      expect(reading.pendingCount, 0);
      expect((reports.single['location'], reports.single['age_ms']), ('0:7', 60000));
      held = {'location': '0:9', 'fraction': 0.9, 'finished': false, 'updated_at': 9};
      expect((await reading.latest('e1'))!.location, '0:9', reason: 'read elsewhere since');
    });
  });
}
