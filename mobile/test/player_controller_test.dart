import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:shelfphonic/api/errors.dart';
import 'package:shelfphonic/api/models.dart';
import 'package:shelfphonic/data/json_file.dart';
import 'package:shelfphonic/downloads/downloads.dart';
import 'package:shelfphonic/player/engine.dart';
import 'package:shelfphonic/player/formats.dart';
import 'package:shelfphonic/player/player_controller.dart';
import 'package:shelfphonic/progress/progress_sync.dart';

import 'support.dart';

void main() {
  late Directory folder;
  late StandIn server;
  late FakeEngine engine;
  late PlayerController player;
  var now = DateTime(2030);
  Map<String, dynamic>? saved;
  final reports = <Map<String, dynamic>>[];
  var streamLimit = false;

  NowPlaying book() {
    final work = WorkDetail.fromJson(workJson());
    return NowPlaying(work, work.editions.single);
  }

  Future<void> pass(Duration time, {int? index, int? offsetMs}) async {
    now = now.add(time);
    engine.set(index: index, offsetMs: offsetMs);
    await pumpEventQueue();
    await player.tick();
    await pumpEventQueue();
  }

  setUp(() {
    folder = temporary();
    now = DateTime(2030);
    saved = null;
    streamLimit = false;
    reports.clear();
    server = StandIn((request) {
      if (request.url.path.contains('/streams/')) {
        return streamLimit ? failure(409, 'stream_limit') : json(null, 204);
      }
      if (request.method == 'GET') return json(saved);
      final body = jsonDecode(request.body) as Map<String, dynamic>;
      reports.add(body);
      saved = {
        'position_ms': body['position_ms'],
        'finished': false,
        'updated_at': now.millisecondsSinceEpoch,
      };
      return json(saved);
    });
    final api = apiFor(server, now: () => now);
    engine = FakeEngine();
    player = PlayerController(
      engine: engine,
      api: api,
      progress: ProgressSync(api: api, file: JsonFile(File('${folder.path}/p.json')), now: () => now),
      downloads: Downloads(api: api, directory: folder),
      now: () => now,
      ticking: false,
    );
  });

  tearDown(() {
    player.dispose();
    folder.deleteSync(recursive: true);
  });

  test('a book resumes where the server says, in the right file', () async {
    saved = {'position_ms': 130000, 'finished': false, 'updated_at': 1};
    await player.open(book());
    await pumpEventQueue();
    expect((engine.state.index, engine.state.offsetMs), (1, 30000));
    expect(player.chapter!.title, 'Two');
    expect(player.playing, isTrue);
    await player.pause();
    await pumpEventQueue();
    expect(reports, isEmpty, reason: 'opening a book is not being somewhere newer');
  });

  test('a finished book starts again', () async {
    saved = {'position_ms': 200000, 'finished': true, 'updated_at': 1};
    await player.open(book());
    await pumpEventQueue();
    expect(player.positionMs, 0);
  });

  test('the position is saved every ten seconds, and when the system pauses', () async {
    await player.open(book());
    await pumpEventQueue();
    await pass(const Duration(seconds: 5), offsetMs: 5000);
    expect(reports, isEmpty);
    await pass(const Duration(seconds: 5), offsetMs: 10000);
    expect(reports.single['position_ms'], 10000);
    // A call or an unplugged headset pauses the engine, not the controller.
    engine.set(playing: false, offsetMs: 12500);
    await pumpEventQueue();
    expect(reports.last['position_ms'], 12500);
    expect(player.playing, isFalse);
    expect(server.requests.last.body, '{"playing":false}');
  });

  test('seeking and skipping cross files and chapters', () async {
    await player.open(book());
    await pumpEventQueue();
    await player.seek(95000);
    await player.skip(skipForward);
    expect((engine.state.index, engine.state.offsetMs), (1, 25000));
    await player.previousChapter();
    expect(player.positionMs, 100000);
    await player.previousChapter();
    expect(player.positionMs, 0, reason: 'a chapter just begun gives way to the one before');
    await player.nextChapter();
    expect(player.positionMs, 100000);
    await player.skip(const Duration(hours: -1));
    expect(player.positionMs, 0);
  });

  test('a sleep timer pauses at its time, or at the end of the chapter', () async {
    await player.open(book());
    await pumpEventQueue();
    player.setSleep(const Duration(minutes: 1));
    await pass(const Duration(seconds: 30), offsetMs: 30000);
    expect(engine.state.playing, isTrue);
    await pass(const Duration(seconds: 30), offsetMs: 60000);
    expect(engine.state.playing, isFalse);
    expect(player.sleep, isNull);

    await player.play();
    await pumpEventQueue();
    player.sleepAtEndOfChapter();
    await pass(const Duration(seconds: 1), offsetMs: 99000);
    expect(engine.state.playing, isTrue);
    await pass(const Duration(seconds: 1), index: 1, offsetMs: 200);
    expect(engine.state.playing, isFalse);
  });

  test('after a long pause a newer position from another device is taken up', () async {
    await player.open(book());
    await pumpEventQueue();
    await pass(const Duration(seconds: 10), offsetMs: 10000);
    await player.pause();
    await pumpEventQueue();
    now = now.add(const Duration(hours: 1));
    saved = {'position_ms': 150000, 'finished': false, 'updated_at': now.millisecondsSinceEpoch};
    await player.play();
    await pumpEventQueue();
    expect((engine.state.index, engine.state.offsetMs), (1, 50000));
  });

  test('reaching the end saves the whole length and stops', () async {
    await player.open(book());
    await pumpEventQueue();
    engine.set(status: EngineStatus.completed, index: 1, offsetMs: 100000);
    await pumpEventQueue();
    expect(reports.single['position_ms'], 200000);
    expect(player.playing, isFalse);
    await player.play();
    await pumpEventQueue();
    expect(player.positionMs, 0);
    expect(engine.loads, 2);
  });

  test('a full account is told so, and playback stops', () async {
    streamLimit = true;
    await player.open(book());
    await pumpEventQueue();
    await pumpEventQueue();
    expect(player.error, 'message for stream_limit');
    expect(engine.state.playing, isFalse);
  });

  test('an engine failure says why, and pressing play loads again from the same place', () async {
    await player.open(book());
    await pumpEventQueue();
    await player.seek(70000);
    server.offline = true;
    engine.fail();
    await pumpEventQueue();
    expect(player.error, contains("can't be reached"));
    server.offline = false;
    await player.play();
    await pumpEventQueue();
    expect(player.error, isNull);
    expect((engine.loads, engine.state.offsetMs), (2, 70000));
  });

  test('pausing while a book is still loading keeps it paused', () async {
    final opening = player.open(book());
    await player.pause();
    await opening;
    await pumpEventQueue();
    expect(engine.state.playing, isFalse);
  });

  test('a book that fails to play is not saved as somewhere newer', () async {
    saved = {'position_ms': 130000, 'finished': false, 'updated_at': 1};
    await player.open(book());
    await pumpEventQueue();
    engine.fail();
    await pumpEventQueue();
    expect(reports, isEmpty);
  });

  test('skipping while the saved place is still being asked for moves from that place', () async {
    saved = {'position_ms': 130000, 'finished': false, 'updated_at': 1};
    final answered = Completer<void>();
    final answer = server.answer;
    server.answer = (request) async {
      if (request.url.path.endsWith('/progress') && request.method == 'GET') await answered.future;
      return answer(request);
    };
    final opening = player.open(book());
    await pumpEventQueue();
    final skipped = player.skip(skipForward);
    await pumpEventQueue();
    expect(reports, isEmpty, reason: 'the start of the book is not where it was left');
    answered.complete();
    await Future.wait([opening, skipped]);
    await pumpEventQueue();
    expect(reports.map((r) => r['position_ms']), [160000]);
    expect((engine.state.index, engine.state.offsetMs), (1, 60000));
  });

  test('a seek while the files are loading is where it plays', () async {
    saved = {'position_ms': 130000, 'finished': false, 'updated_at': 1};
    final loaded = Completer<void>();
    engine.holding = loaded.future;
    final opening = player.open(book());
    await pumpEventQueue();
    expect(player.loading, isTrue);
    await player.seek(20000);
    await player.play();
    expect(engine.state.playing, isFalse, reason: 'not before it has loaded');
    loaded.complete();
    await opening;
    await pumpEventQueue();
    expect((engine.state.index, engine.state.offsetMs, engine.state.playing), (0, 20000, true));
    expect(player.positionMs, 20000);
  });

  test('a streamed book is loaded again if the address it came from is gone', () async {
    await player.open(book());
    await pumpEventQueue();
    await pass(const Duration(seconds: 3), offsetMs: 3000);
    await player.pause();
    await pumpEventQueue();
    engine.hasMoved = true;
    await player.play();
    await pumpEventQueue();
    expect((engine.loads, engine.state.offsetMs, engine.state.playing), (2, 3000, true));
  });

  NowPlaying episode([int? listed]) =>
      NowPlaying.episode(EpisodeDetail.fromJson(episodeDetailJson(durationMs: listed)));

  test('an episode takes the length the player finds, and is finished at its end', () async {
    await player.open(episode());
    await pumpEventQueue();
    expect(player.current!.timeline.known, isFalse);
    expect(engine.sources.single.episode, isTrue);
    engine.set(durationMs: 60000);
    await pumpEventQueue();
    expect(player.current!.timeline.durationMs, 60000);
    await pass(const Duration(seconds: 10), offsetMs: 10000);
    expect(reports.last['duration_ms'], 60000);
    engine.set(status: EngineStatus.completed, offsetMs: 60000);
    await pumpEventQueue();
    expect((reports.last['position_ms'], reports.last['finished']), (60000, true));
    expect(server.calls, contains('PUT /episodes/ep1/progress'));
  });

  test('an episode that stops short of its length is not taken as finished', () async {
    await player.open(episode(90000));
    await pumpEventQueue();
    engine.set(durationMs: 60000);
    await pass(const Duration(seconds: 3), offsetMs: 3000);
    engine.set(status: EngineStatus.completed);
    await pumpEventQueue();
    expect(player.error, 'The episode stopped before its end. Press play to try again.');
    expect(player.playing, isFalse);
    expect(reports.last['position_ms'], 3000);
    expect(reports.last.containsKey('finished'), isFalse);
    await player.play();
    await pumpEventQueue();
    expect((engine.loads, engine.state.offsetMs), (2, 3000));
  });

  group('audio an iPhone cannot play', () {
    NowPlaying ogg() {
      final json = workJson();
      for (final file in ((json['editions'] as List).single as Map)['files'] as List) {
        (file as Map)['format'] = 'ogg';
      }
      final work = WorkDetail.fromJson(json);
      return NowPlaying(work, work.editions.single);
    }

    setUp(() => debugDefaultTargetPlatformOverride = TargetPlatform.iOS);
    tearDown(() => debugDefaultTargetPlatformOverride = null);

    test('is asked for converted, even if a copy is on the phone', () async {
      final usual = server.answer;
      server.answer = (request) =>
          request.url.path.endsWith('output.m3u8') ? http.Response('#EXTM3U', 200) : usual(request);
      await player.open(ogg());
      await pumpEventQueue();
      expect(engine.sources.map((s) => (s.converted, s.local)), [(true, null), (true, null)]);
      expect(server.calls, contains('GET /files/f1/hls/output.m3u8'));
      expect(player.playing, isTrue);
    });

    test('is explained when the server does not convert, and tried again on play', () async {
      final usual = server.answer;
      var off = true;
      server.answer = (request) {
        if (!request.url.path.endsWith('output.m3u8')) return usual(request);
        return off ? failure(404, 'conversion_off') : http.Response('#EXTM3U', 200);
      };
      await player.open(ogg());
      await pumpEventQueue();
      expect(player.error, "This phone can't play OGG audio, and converting is turned off on the server.");
      expect((engine.loads, player.playing), (0, false));

      off = false;
      await player.play();
      await pumpEventQueue();
      expect((engine.loads, engine.state.playing, player.error), (1, true, null));
    });

    test('is played as it is on Android', () async {
      debugDefaultTargetPlatformOverride = TargetPlatform.android;
      await player.open(ogg());
      await pumpEventQueue();
      expect(engine.sources.map((s) => s.converted), [false, false]);
    });
  });

  test('why audio could not be converted is said', () {
    String why(Object error) => conversionRefusal(error, 'wma');
    expect(why(ApiException(404, 'not_found', '')), contains("can't convert it for the app"));
    expect(why(ApiException(404, 'not_on_server', '')), contains('its own copy of the episode'));
    expect(why(Unreachable('')), contains('needs a connection'));
  });

  test('closing saves the place and gives up the stream', () async {
    await player.open(book());
    await pumpEventQueue();
    await pass(const Duration(seconds: 3), offsetMs: 3000);
    await player.close();
    await pumpEventQueue();
    expect(reports.single['position_ms'], 3000);
    expect(server.calls, contains('DELETE /streams/e1'));
    expect(player.current, isNull);
  });
}
