import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:material_ui/material_ui.dart';
import 'package:shelfphonic/account/app_state.dart';
import 'package:shelfphonic/ui/app.dart';

import 'support.dart';

void main() {
  late Directory folder;
  late MemoryVault vault;
  late StandIn server;
  late AppState state;
  late FakeEngine engine;

  /// The books of the one playlist there is.
  final listed = <String>[];

  Map<String, dynamic> playlist() => {
    'id': 'p1',
    'library_id': 'l1',
    'kind': 'playlist',
    'name': 'Later',
    'description': null,
    'edition_ids': listed,
    'created_at': 1,
    'updated_at': 1,
    'entries': [
      for (final id in listed) {'edition_id': id, 'work': workJson()},
    ],
  };

  /// Bookmarks as a server would keep them, by second.
  final marks = <int, String>{};

  http.Response answer(http.Request request) {
    final path = request.url.path.replaceFirst('/api/v1', '');
    final work = workJson();
    return switch ((request.method, path)) {
      ('GET', '/setup') => json({'needs_setup': false}),
      ('POST', '/auth/login') =>
        (jsonDecode(request.body) as Map)['code'] == null ? failure(401, 'code_required') : json(grant(9)),
      ('GET', '/auth/me') => json(me()),
      ('GET', '/libraries') => json([
        {'id': 'l1', 'name': 'Books'},
      ]),
      ('GET', '/works') => json({
        'items':
            request.url.queryParameters['q'] == 'nothing' ||
                request.url.queryParameters.containsKey('progress')
            ? <Object>[]
            : [work],
        'total': request.url.queryParameters['q'] == 'nothing' ? 0 : 1,
        'page': 1,
      }),
      ('GET', '/works/w1') => json(work),
      ('GET', '/editions/e1/progress') => json(null),
      ('GET', '/lists') => json(listed.isEmpty ? <Object>[] : [playlist()]),
      ('GET', '/lists/p1') => json(playlist()),
      ('POST', '/lists') => () {
        listed.addAll(((jsonDecode(request.body) as Map)['edition_ids'] as List).cast<String>());
        return json(playlist(), 201);
      }(),
      ('DELETE', '/lists/p1/items/e1') => () {
        listed.remove('e1');
        return json(playlist());
      }(),
      ('GET', '/editions/e1/bookmarks') => json([
        for (final mark in marks.entries)
          {'edition_id': 'e1', 'seconds': mark.key, 'title': mark.value, 'created_at': 1},
      ]),
      ('PUT', '/editions/e1/bookmarks/30') => () {
        marks[30] = (jsonDecode(request.body) as Map)['title'] as String;
        return json({'edition_id': 'e1', 'seconds': 30, 'title': marks[30], 'created_at': 1});
      }(),
      ('DELETE', '/editions/e1/bookmarks/30') => () {
        marks.remove(30);
        return http.Response('', 204);
      }(),
      ('PUT', '/streams/e1') || ('DELETE', '/streams/e1') => http.Response('', 204),
      ('PUT', '/streams/ep1') || ('DELETE', '/streams/ep1') => http.Response('', 204),
      ('GET', '/podcasts') => json([
        {'id': 'p1', 'title': 'Road Talk', 'author': 'Ann', 'episode_count': 1, 'cover': null},
      ]),
      ('GET', '/podcasts/continue') => json(<Object>[]),
      ('GET', '/podcasts/p1') => json({
        'podcast': {'id': 'p1', 'title': 'Road Talk', 'author': 'Ann', 'episode_count': 1, 'cover': null},
        'episodes': [episodeJson()],
        'more': false,
      }),
      ('GET', '/episodes/ep1') => json(episodeDetailJson()),
      ('GET', '/episodes/ep1/progress') => json(null),
      ('POST', '/auth/logout') => http.Response('', 204),
      _ => failure(404, 'not_found'),
    };
  }

  setUp(() {
    folder = temporary();
    vault = MemoryVault();
    server = StandIn(answer);
    engine = FakeEngine();
    state = AppState(
      vault: vault,
      httpClient: server.client,
      directory: folder,
      userAgent: 'test',
      periodic: false,
      engineFor: (_) async => (engine: engine, close: () async {}),
    );
  });

  tearDown(() => folder.deleteSync(recursive: true));

  Future<void> start(WidgetTester tester) async {
    tester.view.physicalSize = const Size(1200, 3600);
    addTearDown(tester.view.resetPhysicalSize);
    state.restore();
    await tester.pumpWidget(ShelfphonicApp(state: state));
    await tester.pumpAndSettle();
  }

  Future<void> locate(WidgetTester tester, String address) async {
    await tester.enterText(find.byKey(const Key('address')), address);
    await tester.tap(find.byKey(const Key('continue')));
    await tester.pumpAndSettle();
  }

  testWidgets('plain http is refused over the internet and needs consent at home', (tester) async {
    await start(tester);
    await locate(tester, 'http://books.example.com');
    expect(find.textContaining('does not use https'), findsOneWidget);
    await locate(tester, 'http://192.168.1.5:8080');
    expect(find.text('This connection is not private'), findsOneWidget);
    await tester.tap(find.text('Cancel'));
    await tester.pumpAndSettle();
    expect(server.requests, isEmpty, reason: 'nothing was sent without consent');
    expect(find.byKey(const Key('password')), findsNothing);
    await locate(tester, 'http://192.168.1.5:8080');
    await tester.tap(find.text('Use it anyway'));
    await tester.pumpAndSettle();
    expect(find.byKey(const Key('password')), findsOneWidget);
    expect(find.text('Not private: no https.'), findsOneWidget);
  });

  testWidgets('sign in with a code, browse, play and sign out', (tester) async {
    await start(tester);
    await locate(tester, 'books.example.com');
    await tester.enterText(find.byKey(const Key('username')), 'ann');
    await tester.enterText(find.byKey(const Key('password')), 'correct horse battery');
    await tester.tap(find.byKey(const Key('continue')));
    await tester.pumpAndSettle();
    await tester.enterText(find.byKey(const Key('code')), '123456');
    await tester.tap(find.byKey(const Key('continue')));
    await tester.pumpAndSettle();
    expect(jsonDecode(vault.values['session']!)['refresh_token'], 'refresh-9');
    expect(vault.values['session'], isNot(contains('correct horse')));

    expect(find.text('The Long Road'), findsOneWidget);
    await tester.enterText(find.byKey(const Key('search')), 'nothing');
    await tester.pumpAndSettle(const Duration(seconds: 1));
    expect(find.text('No books found.'), findsOneWidget);
    await tester.enterText(find.byKey(const Key('search')), '');
    await tester.pumpAndSettle(const Duration(seconds: 1));

    await tester.tap(find.text('The Long Road'));
    await tester.pumpAndSettle();
    expect(find.text('A book about a road.'), findsOneWidget);
    expect(find.byKey(const Key('download')), findsOneWidget);
    await tester.tap(find.byKey(const Key('play')));
    await tester.pumpAndSettle();
    expect(find.text('Now playing'), findsOneWidget);
    expect(engine.state.playing, isTrue);
    await tester.tap(find.byTooltip('Forward 30 seconds'));
    await tester.pumpAndSettle();
    expect(engine.state.offsetMs, 30000);
    await tester.tap(find.byKey(const Key('toggle')));
    await tester.pumpAndSettle();
    expect(engine.state.playing, isFalse);

    // A bookmark where the listener is, gone back to from elsewhere, and deleted.
    await tester.tap(find.text('Bookmarks'));
    await tester.pumpAndSettle();
    expect(find.text('No bookmarks in this book yet.'), findsOneWidget);
    await tester.enterText(find.byKey(const Key('bookmark-name')), 'The bridge');
    await tester.tap(find.byKey(const Key('bookmark-add')));
    await tester.pumpAndSettle();
    expect(marks, {30: 'The bridge'});
    await tester.tapAt(const Offset(10, 10));
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('Forward 30 seconds'));
    await tester.pumpAndSettle();
    expect(engine.state.offsetMs, 60000);
    await tester.tap(find.text('Bookmarks'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('The bridge'));
    await tester.pumpAndSettle();
    expect(engine.state.offsetMs, 30000);
    await tester.tap(find.text('Bookmarks'));
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('Delete bookmark'));
    await tester.pumpAndSettle();
    expect(marks, isEmpty);
    await tester.tapAt(const Offset(10, 10));
    await tester.pumpAndSettle();

    // Back to the home screen, and out. The stand-in has no route for progress reports, so
    // the place is still waiting, which signing out has to say.
    await tester.pageBack();
    await tester.pumpAndSettle();
    await tester.pageBack();
    await tester.pumpAndSettle();
    server.answer = (request) =>
        request.url.path.endsWith('/progress') ? failure(503, 'busy') : answer(request);
    await tester.tap(find.text('Account'));
    await tester.pumpAndSettle();
    // Android Auto is off until asked for.
    bool car() => tester.widget<SwitchListTile>(find.byKey(const Key('car'))).value;
    expect(car(), isFalse);
    await tester.tap(find.byKey(const Key('car')));
    await tester.pumpAndSettle();
    expect(car(), isTrue);
    await tester.tap(find.byKey(const Key('sign-out')));
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(TextButton, 'Sign out'));
    await tester.pumpAndSettle();
    final logout = server.requests.lastWhere((r) => r.url.path.endsWith('/auth/logout'));
    expect(logout.body, contains('refresh-9'));
    expect(vault.values, isEmpty);
    expect(find.byKey(const Key('address')), findsOneWidget);
    expect(Directory('${folder.path}/accounts').listSync(), isEmpty);
  });

  testWidgets('a book is queued, put on a new playlist, played from it and taken off', (tester) async {
    server.answer = (request) => request.url.path.endsWith('/auth/login') ? json(grant(9)) : answer(request);
    await start(tester);
    await locate(tester, 'books.example.com');
    await tester.enterText(find.byKey(const Key('username')), 'ann');
    await tester.enterText(find.byKey(const Key('password')), 'correct horse battery');
    await tester.tap(find.byKey(const Key('continue')));
    await tester.pumpAndSettle();
    await tester.tap(find.text('The Long Road'));
    await tester.pumpAndSettle();

    await tester.tap(find.byKey(const Key('queue-add')));
    await tester.pumpAndSettle();
    expect(state.account!.queue.items.single.id, 'e1');

    await tester.tap(find.byKey(const Key('list-add')));
    await tester.pumpAndSettle();
    await tester.tap(find.text('New playlist…'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byKey(const Key('list-name')), 'Later');
    await tester.tap(find.text('Save'));
    await tester.pumpAndSettle();
    expect(listed, ['e1']);

    await tester.pageBack();
    await tester.pumpAndSettle();
    await tester.tap(find.text('Lists'));
    await tester.pumpAndSettle();
    expect(find.text('1 to play next, on this phone'), findsOneWidget);
    await tester.tap(find.text('Later'));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const Key('play-list')));
    await tester.pumpAndSettle();
    expect(find.text('Now playing'), findsOneWidget);
    expect(engine.state.playing, isTrue);
    expect(state.account!.player.listed, isTrue);
    expect(state.account!.queue.items, isEmpty, reason: 'what is opened leaves the queue');
    await tester.tap(find.byKey(const Key('toggle')));
    await tester.pumpAndSettle();

    await tester.pageBack();
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('More'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Remove from this list'));
    await tester.pumpAndSettle();
    expect(find.text('This list is empty.'), findsOneWidget);
    await state.account!.player.close();
  });

  testWidgets('a podcast is opened, an episode lined up and played', (tester) async {
    server.answer = (request) => request.url.path.endsWith('/auth/login') ? json(grant(9)) : answer(request);
    await start(tester);
    await locate(tester, 'books.example.com');
    await tester.enterText(find.byKey(const Key('username')), 'ann');
    await tester.enterText(find.byKey(const Key('password')), 'correct horse battery');
    await tester.tap(find.byKey(const Key('continue')));
    await tester.pumpAndSettle();

    await tester.tap(find.text('Podcasts'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Road Talk'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Road Talk 1'));
    await tester.pumpAndSettle();
    // Notes are text only: a link in a feed is not one here.
    expect(find.text('About the road.'), findsOneWidget);
    await tester.tap(find.byKey(const Key('queue-add')));
    await tester.pumpAndSettle();
    expect(state.account!.queue.items.single.episode, isTrue);

    await tester.tap(find.byKey(const Key('play')));
    await tester.pumpAndSettle();
    expect(find.text('Now playing'), findsOneWidget);
    expect(engine.state.playing, isTrue);
    expect(engine.sources.single.episode, isTrue);
    expect(find.byType(Slider), findsNothing, reason: 'its length is not known yet');
    expect(find.text('Bookmarks'), findsNothing);
    engine.set(durationMs: 60000);
    await tester.pumpAndSettle();
    expect(find.byType(Slider), findsOneWidget);
    await state.account!.player.close();
  });

  testWidgets('an ebook is read, its contents followed and the place kept', (tester) async {
    final work = workJson(files: 0, chapters: []);
    final edition = (work['editions'] as List).single as Map<String, dynamic>;
    edition['kind'] = 'ebook';
    edition['files'] = [
      {'id': 'f9', 'name': 'a.epub', 'format': 'epub', 'size': 100, 'duration_ms': null},
    ];
    work['kinds'] = ['ebook'];
    final places = <String>[];
    Map<String, dynamic>? there;
    String chapter(int number) =>
        '<html><body><h1>Part $number</h1>${'<p>Line of part $number.</p>' * 80}</body></html>';
    server.answer = (request) {
      final path = request.url.path.replaceFirst('/api/v1', '');
      if (path == '/auth/login') return json(grant(9));
      if (path == '/works/w1') return json(work);
      if (path == '/editions/e1/book') {
        return json({
          'format': 'epub',
          'chapters': [
            {'path': '1.xhtml', 'size': 100},
            {'path': '2.xhtml', 'size': 100},
          ],
          'contents': [
            {'title': 'Second part', 'chapter': 1, 'anchor': null, 'depth': 0},
          ],
          'pages': 0,
          'right_to_left': false,
        });
      }
      if (path == '/editions/e1/book/resource') {
        return http.Response(chapter(request.url.queryParameters['path'] == '1.xhtml' ? 1 : 2), 200);
      }
      if (path == '/editions/e1/reading') {
        if (request.method == 'GET') return json(there);
        final body = jsonDecode(request.body) as Map<String, dynamic>;
        places.add(body['location'] as String);
        return json({
          'location': body['location'],
          'fraction': body['fraction'],
          'finished': false,
          'updated_at': 1,
        });
      }
      return answer(request);
    };
    await start(tester);
    tester.view.physicalSize = const Size(1200, 2400);
    await locate(tester, 'books.example.com');
    await tester.enterText(find.byKey(const Key('username')), 'ann');
    await tester.enterText(find.byKey(const Key('password')), 'correct horse battery');
    await tester.tap(find.byKey(const Key('continue')));
    await tester.pumpAndSettle();
    await tester.tap(find.text('The Long Road'));
    await tester.pumpAndSettle();
    expect(find.byKey(const Key('play')), findsNothing);

    // A chapter is read on another thread, which the test's own clock does not move.
    Future<void> read() async {
      for (var i = 0; i < 100; i++) {
        await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 20)));
        await tester.pump();
        if (find.byType(CustomScrollView).evaluate().isNotEmpty) break;
      }
      await tester.pumpAndSettle();
    }

    await tester.tap(find.byKey(const Key('read')));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 500));
    await read();
    expect(find.text('Part 1', findRichText: true), findsOneWidget);
    await tester.pump(const Duration(seconds: 3));
    expect(places, isEmpty, reason: 'opening a book is not reading further in it');

    await tester.drag(find.byType(CustomScrollView).last, const Offset(0, -600));
    await tester.pumpAndSettle();
    await tester.pump(const Duration(seconds: 3));
    await tester.pumpAndSettle();
    expect(places.single, matches(RegExp(r'^0:[1-9]\d*$')));

    await tester.tap(find.byTooltip('Contents'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Second part'));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 500));
    await read();
    expect(find.text('Part 2', findRichText: true), findsOneWidget);
    await tester.pageBack();
    await tester.pumpAndSettle();
    expect(places.last, '1:0');

    // Read from the start without the server's place, which was further on.
    there = {'location': '1:0', 'fraction': 0.8, 'finished': false, 'updated_at': 2};
    File('${state.account!.directory.path}/reading.json').writeAsStringSync(
      jsonEncode({
        'e1': {'location': '0:0', 'fraction': 0.0, 'finished': false, 'pending': true, 'unsure': true},
      }),
    );
    final sent = places.length;
    await tester.tap(find.byKey(const Key('read')));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 500));
    await read();
    expect(find.text('Part 1', findRichText: true), findsOneWidget);
    await tester.tap(find.text('Go to 80%'));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 500));
    await read();
    expect(find.text('Part 2', findRichText: true), findsOneWidget);
    expect(places, hasLength(sent), reason: 'the server place was not written over');
  });

  testWidgets('signing out without a connection revokes when the app next starts', (tester) async {
    vault.values['session'] = jsonEncode({
      'server': 'https://books.example.com',
      'refresh_token': 'r',
      'user': me(),
    });
    server.offline = true;
    await start(tester);
    expect(
      find.textContaining('Books kept on this phone'),
      findsOneWidget,
      reason: 'signed in without a server',
    );
    await state.signOut();
    await tester.pumpAndSettle();
    expect(vault.values.keys, ['revoke']);
    server.offline = false;
    await state.restore();
    await tester.pumpAndSettle();
    expect(server.calls.last, 'POST /auth/logout');
    expect(vault.values, isEmpty);
  });

  testWidgets('a sign-in ended by the server returns to the sign-in screen', (tester) async {
    vault.values['session'] = jsonEncode({
      'server': 'https://books.example.com',
      'refresh_token': 'r',
      'user': me(),
    });
    state = AppState(
      vault: vault,
      httpClient: MockClient((_) async => failure(401, 'unauthorized')),
      directory: folder,
      userAgent: 'test',
      periodic: false,
      engineFor: (_) async => (engine: engine, close: () async {}),
    );
    await start(tester);
    expect(find.text('Your sign-in has ended. Sign in again.'), findsOneWidget);
    expect(vault.values, isEmpty);
  });
}
