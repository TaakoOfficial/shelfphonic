import 'dart:async';
import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:shelfphonic/api/client.dart';
import 'package:shelfphonic/api/errors.dart';
import 'package:shelfphonic/api/models.dart';
import 'package:shelfphonic/api/server_address.dart';
import 'package:shelfphonic/data/covers.dart';

import 'support.dart';

void main() {
  test('requests at the same moment share one refresh, saved before it is used', () async {
    final server = StandIn((_) => json(<String, Object>{}));
    final saved = Completer<void>();
    final api = apiFor(server, save: (_) => saved.future);
    final both = Future.wait([api.get('/a'), api.get('/b')]);
    await pumpEventQueue();
    expect(server.calls, ['POST /auth/refresh'], reason: 'nothing is sent until the new token is kept');
    saved.complete();
    await both;
    expect(server.refreshes, 1);
    expect(server.requests.skip(1).map((r) => r.headers['authorization']), everyElement('Bearer access-1'));
  });

  test('an access token about to run out is renewed, and a refused one is renewed once', () async {
    var now = DateTime(2030);
    var refuse = false;
    final server = StandIn((_) => refuse ? failure(401, 'unauthorized') : json(<String, Object>{}));
    final saved = <String>[];
    var ended = false;
    final api = apiFor(server, save: (t) async => saved.add(t), ended: () => ended = true, now: () => now);
    await api.get('/a');
    now = now.add(const Duration(minutes: 15));
    await api.get('/a');
    expect(saved, ['refresh-1', 'refresh-2']);
    refuse = true;
    await expectLater(api.get('/a'), throwsA(isA<SessionEnded>()));
    expect(server.refreshes, 3);
    expect(ended, isTrue);
    final sent = server.requests.length;
    await expectLater(api.get('/a'), throwsA(isA<SessionEnded>()));
    expect(server.requests, hasLength(sent), reason: 'nothing more is sent for an ended sign-in');
  });

  test('a redirect is not followed, so the token goes nowhere else', () async {
    final server = StandIn(
      (_) => http.Response('', 307, headers: {'location': 'https://elsewhere.example/x'}),
    );
    final api = apiFor(server);
    await expectLater(
      api.get('/files/f1/stream'),
      throwsA(isA<ApiException>().having((e) => e.code, 'code', 'redirected')),
    );
    expect(server.requests.map((r) => r.url.host).toSet(), {'books.example.com'});
    expect(server.requests.every((r) => !r.followRedirects), isTrue);
  });

  test('signing in asks for the token in the answer and sends a code only when given', () async {
    final server = StandIn((request) => failure(401, 'code_required'));
    final where = ServerAddress.parse('https://books.example.com');
    await expectLater(
      signIn(server.client, where, username: 'ann', password: 'pw', userAgent: 'test'),
      throwsA(isA<ApiException>().having((e) => e.code, 'code', 'code_required')),
    );
    expect(server.requests.single.body, '{"username":"ann","password":"pw","token_delivery":"body"}');
  });

  test('something else at the address is not taken for a server', () async {
    final server = StandIn((_) => http.Response('<html>', 200));
    await expectLater(
      probeServer(server.client, ServerAddress.parse('https://books.example.com')),
      throwsA(isA<ApiException>().having((e) => e.code, 'code', 'not_shelfphonic')),
    );
  });

  test('a cover is fetched once for those who ask together, and then kept', () async {
    final folder = temporary();
    addTearDown(() => folder.deleteSync(recursive: true));
    final server = StandIn((_) => http.Response.bytes([1, 2, 3], 200));
    final covers = Covers(api: apiFor(server), directory: folder);
    final work = WorkSummary.fromJson(workJson()..['cover'] = {'version': 'abc', 'width': 1, 'height': 1});
    final both = await Future.wait([covers.file(work), covers.file(work)]);
    expect(both.map((f) => f!.readAsBytesSync()), everyElement([1, 2, 3]));
    await covers.file(work);
    expect(server.calls.where((c) => c.contains('/cover')), hasLength(1));
  });

  // Widget tests, for a clock that can be moved by hand.
  testWidgets('a whole file may take as long as it keeps arriving, up to a size', (tester) async {
    late StreamController<List<int>> body;
    int? length;
    final api = ApiClient(
      server: ServerAddress.parse('https://books.example.com'),
      httpClient: MockClient.streaming((request, _) async {
        if (request.url.path.endsWith('/auth/refresh')) {
          return http.StreamedResponse(Stream.value(utf8.encode(jsonEncode(grant(1)))), 200);
        }
        body = StreamController<List<int>>();
        return http.StreamedResponse(body.stream, 200, contentLength: length);
      }),
      refreshToken: 'refresh-0',
      userAgent: 'test',
      saveRefreshToken: (_) async {},
      onSessionEnded: () {},
    );
    Object? got;
    // Ending a stream finishes on the real event loop, which the test's clock does not turn.
    Future<void> settle() async {
      await tester.runAsync(() => Future<void>.delayed(Duration.zero));
      await tester.pump();
    }

    Future<void> ask() async {
      got = null;
      unawaited(() async {
        try {
          got = await api.bytes('/a', null, 5);
        } on Exception catch (error) {
          got = error;
        }
      }());
      await tester.pump();
    }

    await ask();
    for (var i = 0; i < 5; i++) {
      await tester.pump(const Duration(seconds: 15));
      body.add([i]);
    }
    unawaited(body.close());
    await settle();
    expect(got, [0, 1, 2, 3, 4]);

    await ask();
    await tester.pump(const Duration(seconds: 21));
    await settle();
    expect(got, isA<Unreachable>());

    await ask();
    body.add([1, 2, 3]);
    body.add([4, 5, 6]);
    await settle();
    expect(got, isA<ApiException>().having((e) => e.code, 'code', 'too_large'));

    length = 6;
    await ask();
    await settle();
    expect(got, isA<ApiException>().having((e) => e.code, 'code', 'too_large'));
  });

  testWidgets('converted audio is given longer to begin', (tester) async {
    final server = StandIn(
      (_) => Future.delayed(const Duration(seconds: 45), () => json(<String, Object>{})),
    );
    final api = apiFor(server);
    final got = <String, Object?>{};
    for (final path in ['/files/f1/hls/seg-0.ts', '/files/f1/stream']) {
      unawaited(() async {
        try {
          got[path] = (await api.open('GET', path)).statusCode;
        } on Exception catch (error) {
          got[path] = error;
        }
      }());
    }
    for (var i = 0; i < 60; i++) {
      await tester.pump(const Duration(seconds: 1));
    }
    expect(got['/files/f1/hls/seg-0.ts'], 200);
    expect(got['/files/f1/stream'], isA<Unreachable>());
  });

  group('without https', () {
    final home = ServerAddress.parse('http://nas:8080');
    final proof = ServerProof.fromJson(proofKey);
    late bool ended;

    ApiClient api(StandIn server) => ApiClient(
      server: home,
      httpClient: server.client,
      refreshToken: 'refresh-0',
      userAgent: 'test',
      proof: proof,
      saveRefreshToken: (_) async {},
      onSessionEnded: () => ended = true,
    );

    setUp(() => ended = false);

    test('no token is sent to what cannot show it is the server', () async {
      for (final reply in [
        failure(401, 'unauthorized'),
        json({'proof': 'guess'}),
        http.Response('<p>', 200),
      ]) {
        final sent = <http.Request>[];
        final stranger = MockClient((request) async {
          sent.add(request);
          return reply;
        });
        final client = ApiClient(
          server: home,
          httpClient: stranger,
          refreshToken: 'refresh-0',
          userAgent: 'test',
          proof: proof,
          saveRefreshToken: (_) async {},
          onSessionEnded: () => ended = true,
        );
        await expectLater(client.get('/a'), throwsA(isA<Unconfirmed>()));
        expect(await revokeSession(stranger, home, 'refresh-0', proof: proof), isFalse);
        expect(sent.map((r) => r.url.path), everyElement(endsWith('/auth/prove')));
        expect(sent.map((r) => '${r.headers} ${r.body}'), everyElement(isNot(contains('refresh-0'))));
        expect(client.doubt, isNotNull);
        expect(ended, isFalse);
      }
    });

    test('the server is checked before each token, and its refusal is not final', () async {
      var refuse = false;
      final server = StandIn(
        (request) => request.url.path.endsWith('/auth/prove')
            ? proven(request)
            : refuse
            ? failure(401, 'unauthorized')
            : json(<String, Object>{}),
      );
      final client = api(server);
      await client.get('/a');
      expect(server.calls, ['POST /auth/prove', 'POST /auth/prove', 'POST /auth/refresh', 'GET /a']);
      refuse = true;
      await expectLater(client.get('/a'), throwsA(isA<Unconfirmed>()));
      expect(ended, isFalse);
      expect(client.doubt, contains('sign in again'));
      refuse = false;
      await client.get('/a');
      expect(client.doubt, isNull);
    });
  });

  test('an identifier that could leave its folder is refused', () {
    for (final bad in ['../x', 'a/b', r'a\b', '', '..']) {
      expect(() => safeId(bad), throwsFormatException, reason: bad);
    }
    expect(safeId('01J9-abc_X'), '01J9-abc_X');
  });
}
