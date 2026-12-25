import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:flutter/painting.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:shelfphonic/api/client.dart';
import 'package:shelfphonic/api/models.dart' hide Chapter;
import 'package:shelfphonic/api/server_address.dart';
import 'package:shelfphonic/data/json_file.dart';
import 'package:shelfphonic/downloads/downloads.dart';
import 'package:shelfphonic/reader/book.dart';
import 'package:shelfphonic/reader/chapter.dart';
import 'package:shelfphonic/reader/location.dart';
import 'package:shelfphonic/reader/reading_sync.dart';
import 'package:shelfphonic/ui/bounded_image.dart';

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

  test('a chapter that leaves tags open by the thousand is refused before it is parsed', () {
    final watch = Stopwatch()..start();
    for (final tangle in [
      '<div>' * 800000,
      '<div/>' * 100000,
      '<span><div></span>' * 100000,
      '<div></x>' * 100000,
      '<p>' * 300000,
    ]) {
      expect(() => parseChapter('<html><body>$tangle', 'c.html'), throwsFormatException);
    }
    expect(watch.elapsed, lessThan(const Duration(seconds: 20)));
    // Left open as books do, they are read.
    final loose = '<p><b><i>word</b></i>' * 2000 + '<svg><path/><path/></svg>' * 1000;
    expect(parseChapter('<html><body>$loose', 'c.html').blocks, hasLength(2000));
  });

  test('a chapter is read apart, and given up on after a time', () async {
    final bytes = utf8.encode(page('<p>Words.</p>'));
    expect((await readChapter(bytes, 'c.xhtml')).blocks.single.text, 'Words.');
    // Far more than can be read in the time given.
    final long = utf8.encode(page('<p>Words.</p>' * 100000));
    await expectLater(
      readChapter(long, 'c.xhtml', within: const Duration(milliseconds: 1)),
      throwsFormatException,
    );
  });

  test('the pictures held are limited by their bytes', () async {
    var asked = 0;
    final pictures = Pictures((path) async {
      asked++;
      return Uint8List(40);
    }, most: 100);
    for (final path in ['a', 'b', 'a', 'c']) {
      await pictures.get(path);
    }
    expect((asked, pictures.size), (3, 80));
    await pictures.get('a');
    expect(asked, 3, reason: 'used last, so kept');
    await pictures.get('b');
    expect(asked, 4);
    pictures.clear();
    expect(pictures.size, 0);
  });

  testWidgets('a picture claiming enormous dimensions is not decoded', (tester) async {
    // An ordinary one is.
    final dot = base64Decode(
      'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==',
    );
    // A well-formed PNG that says it is 8000 by 8000, with next to nothing in it.
    final header = base64Decode(
      'iVBORw0KGgoAAAANSUhEUgAAH0AAAB9ACAIAAACJkzqjAAAADElEQVR4nGNgoAwAAABAAAG3NHzvAAAAAElFTkSuQmCC',
    );
    Future<Object?> decoded(Uint8List bytes) async {
      Object? refused;
      final done = Completer<void>();
      BoundedImage(bytes, width: 1600, height: 2400)
          .resolve(ImageConfiguration.empty)
          .addListener(
            ImageStreamListener(
              (_, _) => done.complete(),
              onError: (error, _) {
                refused = error;
                done.complete();
              },
            ),
          );
      await done.future;
      return refused;
    }

    await tester.runAsync(() async {
      expect(await decoded(dot), isNull);
      expect('${await decoded(header)}', contains('too large to show'));
    });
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

    ReadingSync sync([String name = 'reading']) =>
        ReadingSync(api: apiFor(server), file: JsonFile(File('${folder.path}/$name.json')));

    Map<String, dynamic> at(String location) => {
      'location': location,
      'fraction': 0.8,
      'finished': false,
      'updated_at': 1,
    };

    test('a book opened without the server does not replace the place it had', () async {
      held = at('0:80');
      final reading = sync();
      server.offline = true;
      expect(await reading.open('e1'), isNull);
      await reading.record('e1', '0:2', 0.02);
      server.offline = false;
      await sync().flush();
      expect(reports, isEmpty);
      expect(reading.conflict('e1')!.location, '0:80');
      expect(reading.local('e1')!.location, '0:2', reason: 'kept until the person chooses');

      await reading.keepMine('e1');
      expect(reports.single['location'], '0:2');
      expect((reading.conflict('e1'), reading.pendingCount), (null, 0));
    });

    test('the server place can be taken over one read without knowing it', () async {
      held = at('0:80');
      final reading = sync();
      server.offline = true;
      await reading.open('e1');
      await reading.record('e1', '0:2', 0.02);
      server.offline = false;
      await reading.flush();
      reading.takeTheirs('e1', reading.conflict('e1')!);
      expect((reading.local('e1')!.location, reading.pendingCount), ('0:80', 0));
      await reading.flush();
      expect(reports, isEmpty);
    });

    test('a place read offline is sent without asking while the server has not moved', () async {
      held = at('0:80');
      final reading = sync();
      await reading.latest('e1');
      server.offline = true;
      expect((await reading.open('e1'))!.location, '0:80');
      await reading.record('e1', '0:81', 0.81);
      server.offline = false;
      await reading.flush();
      await reading.record('e1', '0:82', 0.82);
      expect(reports.map((r) => r['location']), ['0:81', '0:82']);
      expect(reading.conflict('e1'), isNull);
    });

    test('a server too slow to open with is told of, and not written over', () async {
      final reading = sync();
      final slow = Completer<void>();
      final answer = server.answer;
      server.answer = (request) async {
        if (request.method == 'GET') await slow.future;
        return answer(request);
      };
      held = at('0:80');
      ReadingPlace? elsewhere;
      expect(
        await reading.open('e1', patience: Duration.zero, onElsewhere: (place) => elsewhere = place),
        isNull,
      );
      slow.complete();
      await pumpEventQueue();
      expect(elsewhere!.location, '0:80');
      await reading.record('e1', '0:2', 0.02);
      expect(reports, isEmpty);
      expect(reading.conflict('e1')!.location, '0:80');
    });

    test('downloading an ebook fetches the place in it', () async {
      held = at('0:80');
      final api = apiFor(server);
      final reading = sync();
      final downloads = Downloads(api: api, directory: folder, onBook: reading.latest);
      await downloads.download(WorkDetail.fromJson(ebook()), 'e1');
      server.offline = true;
      expect((await reading.open('e1'))!.location, '0:80');
    });

    test('a damaged picture does not fail the download', () async {
      final answer = server.answer;
      server.answer = (request) =>
          request.url.queryParameters['path'] == 'a.png' ? failure(422, 'unreadable_book') : answer(request);
      final downloads = Downloads(api: apiFor(server), directory: folder);
      await downloads.download(WorkDetail.fromJson(ebook()), 'e1');
      expect(downloads.errors, isEmpty);
      expect(downloads.find('e1')!.complete, isTrue);
    });

    test('two readers of one PDF do not write into the same file', () async {
      final bodies = <StreamController<List<int>>>[];
      final api = ApiClient(
        server: ServerAddress.parse('https://books.example.com'),
        httpClient: MockClient.streaming((request, _) async {
          if (request.url.path.endsWith('/auth/refresh')) {
            return http.StreamedResponse(Stream.value(utf8.encode(jsonEncode(grant(1)))), 200);
          }
          bodies.add(StreamController());
          return http.StreamedResponse(bodies.last.stream, 200);
        }),
        refreshToken: 'refresh-0',
        userAgent: 'test',
        saveRefreshToken: (_) async {},
        onSessionEnded: () {},
      );
      final source = BookSource(api: api, editionId: 'e1', kept: (_) => null);
      final scratch = File('${folder.path}/reading/e1.pdf');
      Future<void> arrive() => Future<void>.delayed(const Duration(milliseconds: 100));
      final first = source.file(scratch);
      await arrive();
      bodies[0].add([1, 2]);
      await arrive();
      final second = source.file(scratch);
      await arrive();
      bodies[1].add([5, 6, 7, 8]);
      await bodies[1].close();
      expect((await second).readAsBytesSync(), [5, 6, 7, 8]);
      bodies[0].add([3, 4]);
      await bodies[0].close();
      expect((await first).readAsBytesSync(), [1, 2, 3, 4]);
      expect(scratch.parent.listSync(), hasLength(1));
    });
  });
}
