import 'dart:async';

import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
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

  test('an identifier that could leave its folder is refused', () {
    for (final bad in ['../x', 'a/b', r'a\b', '', '..']) {
      expect(() => safeId(bad), throwsFormatException, reason: bad);
    }
    expect(safeId('01J9-abc_X'), '01J9-abc_X');
  });
}
