import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:shelfphonic/api/models.dart';
import 'package:shelfphonic/data/json_file.dart';
import 'package:shelfphonic/downloads/downloads.dart';
import 'package:shelfphonic/player/engine.dart';
import 'package:shelfphonic/player/player_controller.dart';
import 'package:shelfphonic/progress/listening_log.dart';
import 'package:shelfphonic/progress/progress_sync.dart';

import 'support.dart';

void main() {
  late Directory folder;
  late StandIn server;
  late FakeEngine engine;
  late ListeningLog log;
  late PlayerController player;
  late DateTime now;

  /// The history reports that reached the server, by stretch.
  Map<String, Map<String, dynamic>> heard() => {
    for (final request in server.requests)
      if (request.url.path.contains('/listening/') && !server.offline)
        request.url.pathSegments.last: jsonDecode(request.body) as Map<String, dynamic>,
  };

  ListeningLog newLog() => ListeningLog(
    api: apiFor(server, now: () => now),
    file: JsonFile(File('${folder.path}/listening.json')),
    now: () => now,
  );

  setUp(() {
    folder = temporary();
    now = DateTime(2030, 5, 4, 12);
    server = StandIn((request) {
      if (request.url.path.contains('/listening/')) return http.Response('', 204);
      if (request.method == 'GET') return json(null);
      return json({'position_ms': 0, 'finished': false, 'updated_at': 1});
    });
    log = newLog();
    engine = FakeEngine();
    final api = apiFor(server, now: () => now);
    player = PlayerController(
      engine: engine,
      api: api,
      progress: ProgressSync(api: api, file: JsonFile(File('${folder.path}/p.json')), now: () => now),
      downloads: Downloads(api: api, directory: folder),
      listening: log,
      now: () => now,
      ticking: false,
    );
  });

  tearDown(() {
    player.dispose();
    folder.deleteSync(recursive: true);
  });

  NowPlaying book() {
    final work = WorkDetail.fromJson(workJson());
    return NowPlaying(work, work.editions.single);
  }

  /// Time passes, with the sound at [offsetMs] in the first file.
  Future<void> pass(Duration time, int offsetMs) async {
    now = now.add(time);
    engine.set(offsetMs: offsetMs);
    await pumpEventQueue();
    await player.tick();
    await pumpEventQueue();
  }

  Future<void> listen(int seconds, {int from = 0}) async {
    for (var i = 1; i <= seconds; i++) {
      await pass(const Duration(seconds: 1), from + i * 1000);
    }
  }

  test('time is counted by the clock while heard, not by jumps or speed or pauses', () async {
    await player.open(book());
    await pumpEventQueue();
    await player.setSpeed(2);
    await listen(3);
    await player.seek(60000);
    await listen(2, from: 60000);
    await player.pause();
    await pumpEventQueue();
    // Paused for a minute, then a buffer wait that is not listening either.
    now = now.add(const Duration(minutes: 1));
    await player.play();
    await pumpEventQueue();
    engine.set(status: EngineStatus.loading);
    await pumpEventQueue();
    await pass(const Duration(seconds: 30), 62000);
    engine.set(status: EngineStatus.ready);
    await pass(const Duration(seconds: 1), 63000);
    await pass(const Duration(seconds: 1), 64000);
    await player.pause();
    await pumpEventQueue();

    expect(heard(), hasLength(1), reason: 'one stretch, sent again as it grew');
    final body = heard().values.single;
    expect(body['edition_id'], 'e1');
    expect(body['listened_ms'], 6000);
    expect(body['day'], '2030-05-04');
    expect(body['start_ms'], 1000);
    expect(body['position_ms'], 64000);
    expect(log.pendingCount, 0);
  });

  test('heard offline, it is sent later with its age, once', () async {
    await player.open(book());
    await pumpEventQueue();
    server.offline = true;
    await listen(5);
    await player.pause();
    await pumpEventQueue();
    expect(log.pendingCount, 1);
    final id = (jsonDecode(File('${folder.path}/listening.json').readAsStringSync()) as Map).keys.single;

    // The app is closed and opened again three hours later, with a connection.
    now = now.add(const Duration(hours: 3));
    server.offline = false;
    server.requests.clear();
    final later = newLog();
    await later.flush();
    await later.flush();
    final sent = server.requests.where((r) => r.url.path.contains('/listening/')).toList();
    expect(sent, hasLength(1));
    expect(sent.single.url.pathSegments.last, id);
    final body = jsonDecode(sent.single.body) as Map;
    expect(body['listened_ms'], 5000);
    expect(body['age_ms'], const Duration(hours: 3).inMilliseconds);
    expect(body['began_age_ms'], const Duration(hours: 3, seconds: 5).inMilliseconds);
    expect(later.pendingCount, 0);
  });

  test('a day that ends, or a long break, begins another stretch', () async {
    now = DateTime(2030, 5, 4, 23, 59, 58);
    await player.open(book());
    await pumpEventQueue();
    await listen(4);
    await player.pause();
    await pumpEventQueue();
    now = now.add(const Duration(minutes: 11));
    await player.play();
    await pumpEventQueue();
    await listen(2, from: 4000);
    await player.pause();
    await pumpEventQueue();
    expect(
      [for (final body in heard().values) (body['day'], body['listened_ms'])],
      [('2030-05-04', 1000), ('2030-05-05', 3000), ('2030-05-05', 2000)],
    );
  });

  test('a refusal that may pass keeps the time, one for good drops it', () async {
    var answer = failure(503, 'busy');
    final other = server.answer;
    server.answer = (request) => request.url.path.contains('/listening/') ? answer : other(request);
    await player.open(book());
    await pumpEventQueue();
    await listen(2);
    await player.pause();
    await pumpEventQueue();
    expect(log.pendingCount, 1);
    answer = failure(404, 'edition_not_found');
    await log.flush();
    expect(log.pendingCount, 0);
  });

  test('less than a second is not kept, and time while closed is not counted', () async {
    await player.open(book());
    await pumpEventQueue();
    now = now.add(const Duration(milliseconds: 500));
    await player.pause();
    await pumpEventQueue();
    await player.close();
    expect(log.pendingCount, 0);
    expect(heard(), isEmpty);
    unawaited(log.flush());
  });
}
