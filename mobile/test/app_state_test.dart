import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:shelfphonic/account/app_state.dart';
import 'package:shelfphonic/api/server_address.dart';

import 'support.dart';

/// A key store that is locked for a while.
class LockedVault extends MemoryVault {
  bool locked = true;
  @override
  Future<String?> read(String key) async => locked ? throw Exception('keystore') : super.read(key);
}

String session(String server, {Object? proof = proofKey}) =>
    jsonEncode({'server': server, 'refresh_token': 'r', 'user': me(), 'proof': proof});

void main() {
  late Directory folder;
  late MemoryVault vault;
  late StandIn server;
  late FakeEngine engine;

  http.Response answer(http.Request request) => switch (request.url.path.replaceFirst('/api/v1', '')) {
    '/auth/login' => json({...grant(9), 'server_proof': proofKey}),
    '/auth/prove' => proven(request),
    '/auth/logout' => http.Response('', 204),
    '/auth/me' => json(me()),
    _ => failure(404, 'not_found'),
  };

  AppState app({http.Client? client}) => AppState(
    vault: vault,
    httpClient: client ?? server.client,
    directory: folder,
    userAgent: 'test',
    periodic: false,
    engineFor: (_) async => (engine: engine, close: () async {}),
  );

  setUp(() {
    folder = temporary();
    vault = MemoryVault();
    server = StandIn(answer);
    engine = FakeEngine();
  });

  tearDown(() => folder.deleteSync(recursive: true));

  Future<void> signInAt(AppState state, String address) =>
      state.signInTo(ServerAddress.parse(address), username: 'ann', password: 'pw');

  test('signing in to the same account by another address keeps its books', () async {
    final state = app();
    await signInAt(state, 'http://192.168.1.5:8080');
    final kept = File('${state.account!.directory.path}/kept')..writeAsStringSync('a book');
    await pumpEventQueue();
    // As after the sign-in ended, or the saved one was lost.
    vault.values.clear();
    final again = app();
    await signInAt(again, 'https://books.example.com');
    expect(kept.existsSync(), isTrue);
    expect(again.account!.directory.path, state.account!.directory.path);
  });

  test('the revocation is kept before it is tried, and only what succeeded is dropped', () async {
    vault.values['session'] = session('https://books.example.com');
    String? keptWhenAsked;
    server.answer = (request) {
      if (request.url.path.endsWith('/auth/logout')) {
        keptWhenAsked = vault.values['revoke'];
        // Another sign-out is noted while this one is on its way.
        final list = jsonDecode(vault.values['revoke'] ?? '[]') as List;
        vault.values['revoke'] = jsonEncode([
          ...list,
          {'server': 'https://other.example.com', 'refresh_token': 'later'},
        ]);
        return request.url.host == 'books.example.com' ? http.Response('', 204) : failure(503, 'busy');
      }
      return answer(request);
    };
    final state = app();
    await state.restore();
    await pumpEventQueue();
    await state.signOut();
    expect(keptWhenAsked, contains('"r'));
    expect((jsonDecode(vault.values['revoke']!) as List).map((i) => (i as Map)['refresh_token']), ['later']);
  });

  test('a saved sign-in that cannot be opened just now is kept, and can be tried again', () async {
    final locked = LockedVault()..values['session'] = session('https://books.example.com');
    vault = locked;
    final state = app();
    await state.restore();
    expect(state.restoreError, isNotNull);
    expect(locked.values, contains('session'));
    locked.locked = false;
    await state.restore();
    expect(state.restoreError, isNull);
    expect(state.account, isNotNull);
  });

  test('nor is one removed when the player or the disk fails', () async {
    vault.values['session'] = session('https://books.example.com');
    final state = AppState(
      vault: vault,
      httpClient: server.client,
      directory: folder,
      userAgent: 'test',
      periodic: false,
      engineFor: (_) async => throw const SocketException('cannot bind'),
    );
    await state.restore();
    expect(state.restoreError, isNotNull);
    expect(vault.values, contains('session'));
  });

  test('a saved sign-in that cannot be read is removed', () async {
    for (final broken in ['{', '[1]', '{"server": 3}']) {
      vault.values['session'] = broken;
      final state = app();
      await state.restore();
      expect(vault.values, isEmpty, reason: broken);
      expect(state.notice, contains('could not be read'));
    }
  });

  test('without https a refusal keeps the sign-in until the person leaves it', () async {
    vault.values['session'] = session('http://nas');
    server.answer = answer;
    final refusing = MockClient(
      (request) async =>
          request.url.path.endsWith('/auth/prove') ? proven(request) : failure(401, 'unauthorized'),
    );
    final state = app(client: refusing);
    await state.restore();
    await pumpEventQueue(times: 100);
    expect(state.account, isNotNull);
    expect(state.account!.api.doubt, contains('sign in again'));
    expect(vault.values, contains('session'));
    final home = state.account!.directory;
    await state.signInAgain();
    expect(state.account, isNull);
    expect(vault.values.keys, ['revoke']);
    expect(home.existsSync(), isTrue, reason: 'books wait for the same account');
  });

  test('a server too old to show who it is is not used without https', () async {
    server.answer = (_) => json(grant(9));
    final state = app();
    await expectLater(signInAt(state, 'http://nas'), throwsA(predicate((e) => '$e'.contains('too old'))));
    expect(vault.values, isEmpty);
  });
}
