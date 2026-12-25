import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:shelfphonic/api/models.dart';
import 'package:shelfphonic/data/covers.dart';
import 'package:shelfphonic/data/json_file.dart';
import 'package:shelfphonic/downloads/downloads.dart';
import 'package:shelfphonic/player/continuation.dart';
import 'package:shelfphonic/player/engine.dart';
import 'package:shelfphonic/player/opener.dart';
import 'package:shelfphonic/player/play_queue.dart';
import 'package:shelfphonic/player/player_controller.dart';
import 'package:shelfphonic/player/rewind.dart';
import 'package:shelfphonic/player/series.dart';
import 'package:shelfphonic/progress/progress_sync.dart';

import 'support.dart';

/// Book [n] of the series: work `wN`, recording `eN`, of two files of 100 s.
Map<String, dynamic> book(int n, {String? sequence}) {
  final work = workJson();
  work['id'] = 'w$n';
  work['title'] = 'Book $n';
  work['series'] = [
    {'id': 's1', 'name': 'The Roads', 'sequence': sequence ?? '$n'},
  ];
  ((work['editions'] as List).single as Map)['id'] = 'e$n';
  return work;
}

void main() {
  late Directory folder;
  late StandIn server;
  late FakeEngine engine;
  late PlayerController player;
  late PlayQueue queue;
  late Continuation continuation;
  late DateTime now;
  var seriesOn = true;
  var rewindOn = false;
  Map<String, dynamic>? saved;
  final reports = <int>[];
  final gone = <String>{};

  setUp(() {
    folder = temporary();
    now = DateTime(2030);
    seriesOn = true;
    rewindOn = false;
    saved = null;
    reports.clear();
    gone.clear();
    server = StandIn((request) {
      final path = request.url.path.replaceFirst('/api/v1', '');
      if (path.startsWith('/streams/')) return json(null, 204);
      if (path.endsWith('/progress')) {
        if (request.method == 'GET') return json(saved);
        final body = jsonDecode(request.body) as Map<String, dynamic>;
        reports.add(body['position_ms'] as int);
        saved = {
          'position_ms': body['position_ms'],
          'finished': false,
          'updated_at': now.millisecondsSinceEpoch,
        };
        return json(saved);
      }
      if (path == '/works') {
        return json({
          'items': [book(1), book(3), book(2)],
          'total': 3,
          'page': 1,
        });
      }
      final found = RegExp(r'^/works/w(\d)$').firstMatch(path);
      if (found != null && !gone.contains('w${found[1]}')) return json(book(int.parse(found[1]!)));
      return failure(404, 'work_not_found');
    });
    final api = apiFor(server, now: () => now);
    engine = FakeEngine();
    final downloads = Downloads(api: api, directory: folder);
    player = PlayerController(
      engine: engine,
      api: api,
      progress: ProgressSync(api: api, file: JsonFile(File('${folder.path}/p.json')), now: () => now),
      downloads: downloads,
      rewind: () => rewindOn,
      now: () => now,
      ticking: false,
    );
    queue = PlayQueue(JsonFile(File('${folder.path}/queue.json')));
    continuation = Continuation(
      player: player,
      queue: queue,
      opener: Opener(
        api: api,
        downloads: downloads,
        covers: Covers(api: api, directory: folder),
      ),
      downloads: downloads,
      series: () => seriesOn,
      now: () => now,
      ticking: false,
    );
  });

  tearDown(() {
    continuation.dispose();
    player.dispose();
    folder.deleteSync(recursive: true);
  });

  NowPlaying playing(int n) {
    final work = WorkDetail.fromJson(book(n));
    return NowPlaying(work, work.editions.single);
  }

  Future<void> finish() async {
    engine.set(status: EngineStatus.completed);
    await pumpEventQueue();
  }

  QueueItem item(int n) => QueueItem(episode: false, id: 'e$n', page: 'w$n', title: 'Book $n', by: 'Ann');

  test('the queue keeps order, a limit, and survives being read again', () {
    for (var i = 1; i <= 3; i++) {
      expect(queue.add(item(i)), isTrue);
    }
    expect(queue.add(item(1)), isTrue, reason: 'already there stays where it is');
    queue.move('e3', -1);
    queue.move('e1', -1);
    queue.remove('e2');
    final again = PlayQueue(JsonFile(File('${folder.path}/queue.json')));
    expect(again.items.map((i) => i.id), ['e1', 'e3']);
    for (var i = 10; again.items.length < mostQueued; i++) {
      again.add(item(i));
    }
    expect(again.add(item(9999)), isFalse);
  });

  test('when a book ends the queue comes first, skipping what is gone', () async {
    queue.add(item(3));
    queue.add(item(2));
    gone.add('w3');
    await player.open(playing(1), rest: [(workId: 'w4', editionId: 'e4')], listed: true);
    await pumpEventQueue();
    await finish();
    expect(player.current!.id, 'e2');
    expect(engine.state.playing, isTrue);
    expect(queue.items, isEmpty);
    expect(continuation.note, contains('Book 3'));
    expect(player.rest, hasLength(1), reason: 'the list carries on after the queue');
  });

  test('then the rest of the list, which stops at its end', () async {
    await continuation.playList([(workId: 'w2', editionId: 'e2'), (workId: 'w3', editionId: 'e3')], 0);
    await pumpEventQueue();
    player.setSleep(const Duration(minutes: 30));
    await finish();
    expect(player.current!.id, 'e3');
    expect(player.sleep, isNotNull, reason: 'the timer carries into the next book');
    await finish();
    expect(continuation.upNext, isNull);
    expect(player.current!.id, 'e3');
  });

  test('then the next of the series, announced first', () async {
    await player.open(playing(1));
    await pumpEventQueue();
    await finish();
    expect(continuation.upNext!.title, 'Book 2');
    expect(continuation.upNext!.sequence, '2');
    now = now.add(const Duration(seconds: 4));
    await continuation.tick();
    expect(continuation.secondsLeft, 6);
    expect(player.current!.id, 'e1');
    now = now.add(const Duration(seconds: 7));
    await continuation.tick();
    await pumpEventQueue();
    expect(player.current!.id, 'e2');
    expect(engine.state.playing, isTrue);
  });

  test('the announcement is called off by the listener or the setting', () async {
    await player.open(playing(1));
    await pumpEventQueue();
    await finish();
    continuation.stay();
    now = now.add(const Duration(minutes: 1));
    await continuation.tick();
    expect(player.current!.id, 'e1');

    await player.play();
    await pumpEventQueue();
    seriesOn = false;
    await finish();
    expect(continuation.upNext, isNull);
  });

  test('a sleep timer at the end of the chapter, or one run out, stops everything', () async {
    queue.add(item(2));
    await player.open(playing(1));
    await pumpEventQueue();
    player.sleepAtEndOfChapter();
    await finish();
    expect(player.current!.id, 'e1');

    await player.play();
    await pumpEventQueue();
    player.setSleep(const Duration(minutes: 1));
    now = now.add(const Duration(minutes: 2));
    await finish();
    expect(player.current!.id, 'e1');
    expect(queue.items, hasLength(1));
  });

  test('reaching the end while paused starts nothing', () async {
    queue.add(item(2));
    await player.open(playing(1));
    await pumpEventQueue();
    await player.pause();
    await pumpEventQueue();
    await finish();
    expect(player.current!.id, 'e1');
  });

  test('numbers in a series', () {
    expect(numbersOf('2.5'), (2.5, 2.5));
    expect(numbersOf('1-3'), (1, 3));
    expect(numbersOf('III'), isNull);
    List<String> after(String? sequence, {bool adjacent = false}) => [
      for (final (w, _) in following(
        [
          for (final (n, s) in ['1-3', '4', '5', '7'].indexed) WorkSummary.fromJson(book(n + 1, sequence: s)),
        ],
        's1',
        after: 'none',
        sequence: sequence,
        adjacent: adjacent,
      ))
        w.title,
    ];
    expect(after('1-3'), ['Book 2', 'Book 3', 'Book 4']);
    expect(after('5', adjacent: true), isEmpty);
    expect(after(null), isEmpty);
  });

  test('how far to step back', () {
    expect(rewindFor(const Duration(seconds: 59)), Duration.zero);
    expect(rewindFor(const Duration(minutes: 1)).inSeconds, 5);
    expect(rewindFor(const Duration(minutes: 10)).inSeconds, 10);
    expect(rewindFor(const Duration(hours: 1)).inSeconds, 20);
    expect(rewindFor(const Duration(days: 2)).inSeconds, 30);
    expect(rewindFor(const Duration(days: -1)), Duration.zero);
  });

  test('stepping back never loses the place, and does not add up', () async {
    rewindOn = true;
    saved = {'position_ms': 90000, 'finished': false, 'updated_at': now.millisecondsSinceEpoch};
    now = now.add(const Duration(hours: 2));
    await player.open(playing(1));
    await pumpEventQueue();
    expect(player.positionMs, 70000);
    expect(engine.state.offsetMs, 70000);

    // Listening again towards the old place saves the old place.
    engine.set(offsetMs: 80000);
    await player.tick();
    await player.pause();
    await pumpEventQueue();
    expect(reports.last, 90000);
    now = now.add(const Duration(minutes: 2));
    await player.play();
    await pumpEventQueue();
    // Already more than the 5 seconds behind it, so not stepped further.
    expect(player.positionMs, 80000);

    // Past it, the place moves again.
    engine.set(offsetMs: 95000);
    await player.tick();
    await player.pause();
    await pumpEventQueue();
    expect(reports.last, 95000);

    // A chosen place is kept as chosen.
    await player.seek(20000);
    now = now.add(const Duration(minutes: 2));
    await player.play();
    await pumpEventQueue();
    expect(player.positionMs, 20000);
  });

  test('a short pause steps nothing', () async {
    rewindOn = true;
    await player.open(playing(1), at: 50000);
    await pumpEventQueue();
    await player.pause();
    await pumpEventQueue();
    now = now.add(const Duration(seconds: 30));
    await player.play();
    await pumpEventQueue();
    expect(player.positionMs, 50000);
  });
}
