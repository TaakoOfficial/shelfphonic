import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:shelfphonic/data/json_file.dart';
import 'package:shelfphonic/progress/progress_sync.dart';

import 'support.dart';

void main() {
  late Directory folder;
  late StandIn server;
  late ProgressSync sync;
  var now = DateTime(2030);

  http.Response held(int position, {int at = 5000}) =>
      json({'position_ms': position, 'finished': false, 'updated_at': at});

  setUp(() {
    folder = temporary();
    now = DateTime(2030);
    server = StandIn((request) => held((jsonDecode(request.body) as Map)['position_ms'] as int));
    sync = ProgressSync(
      api: apiFor(server),
      file: JsonFile(File('${folder.path}/progress.json')),
      now: () => now,
    );
  });

  tearDown(() => folder.deleteSync(recursive: true));

  Map<String, dynamic> lastBody() => jsonDecode(server.requests.last.body) as Map<String, dynamic>;

  test('a position heard without a connection is kept, and sent with its age', () async {
    server.offline = true;
    await sync.record('e1', 42000);
    expect(sync.pendingCount, 1);
    now = now.add(const Duration(hours: 3));
    server.offline = false;
    // A new one, as after the app was closed.
    final again = ProgressSync(
      api: apiFor(server),
      file: JsonFile(File('${folder.path}/progress.json')),
      now: () => now,
    );
    await again.flush();
    expect(lastBody(), {'position_ms': 42000, 'age_ms': const Duration(hours: 3).inMilliseconds});
    expect(again.pendingCount, 0);
  });

  test('when the server holds something newer, that replaces what the phone had', () async {
    server.offline = true;
    await sync.record('e1', 1000);
    server.offline = false;
    server.answer = (_) => held(90000, at: 7000);
    final place = await sync.latest('e1');
    // latest() flushes, then asks again.
    expect(place!.positionMs, 90000);
    expect(place.serverAt, 7000);
    expect(sync.pendingCount, 0);
  });

  test('a clock that went back never makes an old position look new', () async {
    server.offline = true;
    await sync.record('e1', 1000);
    now = now.subtract(const Duration(days: 1));
    server.offline = false;
    await sync.flush();
    expect(lastBody()['age_ms'], greaterThan(const Duration(days: 3000).inMilliseconds));
  });

  test('a position the server refuses for good is dropped, others are kept', () async {
    server.answer = (request) =>
        request.url.path.contains('gone') ? failure(404, 'edition_not_found') : failure(503, 'busy');
    await sync.record('gone', 1);
    await sync.record('busy', 2);
    expect(sync.local('gone'), isNull);
    expect(sync.local('busy')!.pending, isTrue);
  });

  test('a refusal that is not the server\'s own keeps the position', () async {
    server.answer = (request) => request.url.path.contains('blocked')
        ? http.Response('<h1>Forbidden</h1>', 403)
        : failure(404, 'not_found');
    await sync.record('blocked', 1);
    await sync.record('lost', 2);
    expect(sync.pendingCount, 2);
  });

  test('what was heard while an older report was on its way is sent after it', () async {
    final first = Completer<http.Response>();
    server.answer = (request) =>
        (jsonDecode(request.body) as Map)['position_ms'] == 1000 ? first.future : held(2000);
    final sending = sync.record('e1', 1000);
    await pumpEventQueue();
    now = now.add(const Duration(seconds: 10));
    unawaited(sync.record('e1', 2000));
    first.complete(held(1000));
    await sending;
    expect(lastBody()['position_ms'], 2000);
    expect(sync.local('e1')!.positionMs, 2000);
    expect(sync.pendingCount, 0);
  });

  test('without a connection the position on the phone is used', () async {
    await sync.record('e1', 3000);
    server.offline = true;
    expect((await sync.latest('e1'))!.positionMs, 3000);
  });
}
