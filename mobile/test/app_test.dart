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
      ('PUT', '/streams/e1') || ('DELETE', '/streams/e1') => http.Response('', 204),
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
    tester.view.physicalSize = const Size(1200, 2400);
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
