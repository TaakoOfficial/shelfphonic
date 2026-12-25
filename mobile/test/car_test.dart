import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:audio_service/audio_service.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:shelfphonic/account/app_state.dart';
import 'package:shelfphonic/car/car_library.dart';
import 'package:shelfphonic/player/audio_handler.dart';

import 'support.dart';

const address = 'https://books.example.com';

Map<String, dynamic> book(String id, String title, {String? cover, String? edition}) => {
  ...workJson(),
  'id': id,
  'title': title,
  'cover': cover == null ? null : {'version': cover},
  'progress': edition == null ? null : {'edition_id': edition},
};

Map<String, dynamic> page(List<Map<String, dynamic>> items, {int? total, int number = 1}) => {
  'items': items,
  'total': total ?? items.length,
  'page': number,
};

/// The books a stand-in server has.
class Shelf {
  List<Map<String, dynamic>> books = [book('w1', 'The Long Road'), book('w2', 'A Road Less')];
  List<Map<String, dynamic>> started = [];
  List<Map<String, dynamic>> libraries = [
    {'id': 'l1', 'name': 'Books'},
    {'id': 'l2', 'name': 'More'},
  ];

  /// When set, `/works` claims to hold this many and makes them up.
  int? many;

  /// Set to hold back covers.
  Completer<void>? covers;

  Future<http.Response> answer(http.Request request) async {
    final path = request.url.path.replaceFirst('/api/v1', '');
    final query = request.url.queryParameters;
    if (path == '/auth/me') return json(me());
    if (path == '/auth/logout') return http.Response('', 204);
    if (path == '/libraries') return json(libraries);
    if (path.endsWith('/cover')) {
      await covers?.future;
      return http.Response.bytes([1, 2, 3], 200);
    }
    if (path.endsWith('/progress')) {
      if (request.method == 'GET') return json(null);
      final sent = jsonDecode(request.body) as Map<String, dynamic>;
      return json({'position_ms': sent['position_ms'], 'finished': false, 'updated_at': 1});
    }
    if (path == '/works' && query['progress'] == 'started') return json(page(started));
    if (path == '/works') {
      final size = int.parse(query['page_size']!);
      final number = int.parse(query['page'] ?? '1');
      if (many != null) {
        final first = (number - 1) * size;
        return json(
          page(
            [for (var i = first; i < first + size && i < many!; i++) book('n$i', 'Number $i')],
            total: many,
            number: number,
          ),
        );
      }
      final words = (query['q'] ?? '').split(' ');
      return json(
        page([
          for (final item in books)
            if (words.every((item['title'] as String).toLowerCase().contains)) item,
        ]),
      );
    }
    if (path.startsWith('/works/')) {
      final id = path.substring('/works/'.length);
      final found = books.where((b) => b['id'] == id).firstOrNull;
      return found == null ? failure(404, 'work_not_found') : json(found);
    }
    return http.Response('', 204);
  }
}

void main() {
  late Directory folder;
  late MemoryVault vault;
  late Shelf shelf;
  late FakeEngine engine;
  late bool offline;
  late List<http.Request> requests;

  AppState app() => AppState(
    vault: vault,
    httpClient: MockClient((request) async {
      requests.add(request);
      if (offline) throw http.ClientException('no network');
      if (request.url.path.endsWith('/auth/refresh')) return json(grant(1));
      return shelf.answer(request);
    }),
    directory: folder,
    userAgent: 'test',
    periodic: false,
    engineFor: (_) async => (engine: engine, close: () async {}),
  );

  setUp(() {
    folder = temporary();
    vault = MemoryVault()
      ..values['session'] = jsonEncode({'server': address, 'refresh_token': 'r', 'user': me()});
    shelf = Shelf();
    engine = FakeEngine();
    offline = false;
    requests = [];
  });

  tearDown(() async {
    await pumpEventQueue();
    folder.deleteSync(recursive: true);
  });

  /// Signed in, with the car turned on.
  Future<(AppState, CarLibrary)> ready({bool allowed = true}) async {
    final state = app();
    await state.restore();
    if (allowed) state.setCarAllowed(true);
    return (state, CarLibrary(state));
  }

  List<String> ids(List<MediaItem> items) => [for (final item in items) item.id];

  /// Keeps a book on the phone, as a finished download leaves it.
  void keep(AppState state, Map<String, dynamic> work) {
    final home = state.account!.directory;
    File('${home.path}/downloads.json').writeAsStringSync(
      jsonEncode({
        'e1': {'work': work},
      }),
    );
    Directory('${home.path}/books/e1').createSync(recursive: true);
    for (final file in ['f1', 'f2']) {
      File('${home.path}/books/e1/$file').writeAsBytesSync([0]);
    }
  }

  group('what is listed', () {
    test('nothing about the books until the car is turned on', () async {
      final (state, car) = await ready(allowed: false);
      expect(state.carAllowed, isFalse);
      for (final list in [rootId, continueId, downloadsId, librariesId, 'lib:l1']) {
        final items = await car.children(list);
        expect(items.single.title, contains('Turn on Android Auto'), reason: list);
        expect(items.single.playable, isFalse);
      }
      expect(await car.children(recentId), isEmpty);
      expect(await car.search('road'), isEmpty);
      await expectLater(car.choose('book:w1'), throwsA(isA<CarProblem>()));
      await expectLater(car.chooseBySearch('road'), throwsA(isA<CarProblem>()));
      expect(requests.where((r) => r.url.path.contains('/works')), isEmpty);
    });

    test('signed out, one sentence', () async {
      vault.values.clear();
      final (_, car) = await ready(allowed: false);
      expect((await car.children(rootId)).single.title, 'Sign in to Shelfphonic on your phone');
      await expectLater(car.choose('book:w1'), throwsA(isA<CarProblem>()));
    });

    test('a car that asks before the sign-in is opened waits for it', () async {
      final state = app();
      final asked = CarLibrary(state).children(rootId);
      await state.restore();
      state.setCarAllowed(true);
      // The answer waited for the sign-in, and was made after it.
      expect((await asked).map((i) => i.title), isNot(contains('Sign in to Shelfphonic on your phone')));
    });

    test('three folders, then the libraries and their books', () async {
      final (_, car) = await ready();
      final tabs = await car.children(rootId);
      expect(ids(tabs), [continueId, downloadsId, librariesId]);
      expect(tabs.every((t) => t.playable == false), isTrue);
      expect(ids(await car.children(librariesId)), ['lib:l1', 'lib:l2']);
      final books = await car.children('lib:l1');
      expect(ids(books), ['book:w1', 'book:w2']);
      expect(books.first.artist, 'Ann Author');
      final query = requests.last.url.queryParameters;
      expect(query['library'], 'l1');
      expect(query['kind'], 'audiobook');
    });

    test('a single library is opened at once', () async {
      shelf.libraries = [shelf.libraries.first];
      final (_, car) = await ready();
      expect(ids(await car.children(librariesId)), ['book:w1', 'book:w2']);
    });

    test('a large library is split into ranges, and those again', () async {
      shelf.many = 120;
      final (_, car) = await ready();
      final ranges = await car.children('lib:l1');
      expect(ids(ranges), ['lib:l1:0:50', 'lib:l1:50:50', 'lib:l1:100:50']);
      expect(ranges.last.title, '101 – 120');
      final last = await car.children('lib:l1:100:50');
      expect(last.length, 20);
      expect(last.first.title, 'Number 100');

      shelf.many = 6000;
      final top = await car.children('lib:l1');
      expect(ids(top), ['lib:l1:0:2500', 'lib:l1:2500:2500', 'lib:l1:5000:2500']);
      final inner = await car.children('lib:l1:5000:2500');
      expect(inner.length, 20);
      expect(inner.first.id, 'lib:l1:5000:50');
      expect((await car.children('lib:l1:5000:50')).first.title, 'Number 5000');
    });

    test('an identifier that is not one of these has nothing under it', () async {
      final (_, car) = await ready();
      for (final id in [
        '',
        'nothing',
        'lib',
        'lib:../x',
        'lib:l1:x:50',
        'lib:l1:0:7',
        'lib:l1:-50:50',
        'lib:l1:0:999999999999999999999',
        'downloads:1:50',
        'note:Nothing started yet',
      ]) {
        expect(await car.children(id), isEmpty, reason: id);
      }
      for (final id in ['w1', 'book', 'book:', 'book:../w1', 'book:w1:e1:x', 'lib:l1']) {
        await expectLater(car.choose(id), throwsA(isA<CarProblem>()), reason: id);
      }
      expect(requests.where((r) => r.url.path.contains('..')), isEmpty);
    });

    test('without a connection, the books on the phone', () async {
      final (state, car) = await ready();
      keep(state, book('w1', 'The Long Road'));
      await state.account!.progress.record('e1', 1000);
      offline = true;
      expect(ids(await car.children(downloadsId)), ['book:w1:e1']);
      expect(ids(await car.children(continueId)), ['book:w1:e1']);
      final libraries = await car.children(librariesId);
      expect(libraries.single.title, contains("Can't reach your server"));
      expect(libraries.single.title, isNot(contains('example.com')));
    });

    test('covers are copies another app may read, and go when the car is turned off', () async {
      shelf.books = [book('w1', 'The Long Road', cover: 'v1')];
      final (state, car) = await ready();
      final art = (await car.children('lib:l1')).single.artUri!;
      expect(art.scheme, 'content');
      expect(art.host, 'app.shelfphonic.mobile.art');
      expect(art.path, matches(RegExp(r'^/[0-9a-f]{32}\.jpg$')));
      expect(File('${state.carArt.path}${art.path}').readAsBytesSync(), [1, 2, 3]);
      state.setCarAllowed(false);
      expect(state.carArt.existsSync(), isFalse);
    });

    test('a slow cover does not hold up the list, which is offered again when it comes', () async {
      shelf.books = [book('w1', 'The Long Road', cover: 'v1')];
      shelf.covers = Completer<void>();
      final (state, _) = await ready();
      final car = CarLibrary(state, artWait: const Duration(milliseconds: 20));
      var again = 0;
      expect((await car.children('lib:l1', onArt: () => again++)).single.artUri, isNull);
      shelf.covers!.complete();
      await pumpEventQueue(times: 100);
      expect(again, 1);
      expect((await car.children('lib:l1', onArt: () => again++)).single.artUri, isNotNull);
      expect(again, 1);
    });

    test('signing out turns the car off again', () async {
      final (state, car) = await ready();
      await state.signOut();
      expect((await car.children(rootId)).single.title, 'Sign in to Shelfphonic on your phone');
      final again = app();
      vault.values['session'] = jsonEncode({'server': address, 'refresh_token': 'r', 'user': me()});
      await again.restore();
      expect(again.carAllowed, isFalse);
    });
  });

  group('search and play', () {
    test('the title asked for comes first', () async {
      shelf.books = [book('w1', 'Back on the Road Again'), book('w2', 'Road Songs'), book('w3', 'Road')];
      final (_, car) = await ready();
      expect(ids(await car.search('  ROAD ')), ['book:w3', 'book:w2', 'book:w1']);
      expect(await car.search(''), isEmpty);
    });

    test('"play" a title, however the assistant words it', () async {
      final (_, car) = await ready();
      expect((await car.chooseBySearch('the long road')).book.work!.id, 'w1');
      expect((await car.chooseBySearch('the long road audiobook')).book.work!.id, 'w1');
      final spoken = await car.chooseBySearch('something else', {
        'android.intent.extra.title': 'A Road Less',
      });
      expect(spoken.book.work!.id, 'w2');
      await expectLater(car.chooseBySearch('gardening'), throwsA(isA<CarProblem>()));
    });

    test('"play" with nothing named carries on with the last book', () async {
      shelf.started = [book('w2', 'A Road Less')];
      final (_, car) = await ready();
      expect((await car.chooseBySearch('')).book.work!.id, 'w2');
    });

    test('a book by its id, with the recording the person was in', () async {
      final (_, car) = await ready();
      final choice = await car.choose('book:w1');
      expect(choice.book.edition!.id, 'e1');
      await expectLater(car.choose('book:gone'), throwsA(isA<CarProblem>()));
    });

    test('a kept book plays without a connection, and another says why not', () async {
      final (state, car) = await ready();
      keep(state, book('w1', 'The Long Road'));
      offline = true;
      expect((await car.choose('book:w1')).book.work!.id, 'w1');
      expect((await car.choose('book:w1:e1')).book.edition!.id, 'e1');
      expect((await car.chooseBySearch('long road')).book.work!.id, 'w1');
      await expectLater(car.choose('book:w2'), throwsA(isA<CarProblem>()));
    });
  });

  group('the player as a car drives it', () {
    Future<(AppState, ShelfphonicAudioHandler)> driving({bool allowed = true}) async {
      final (state, car) = await ready(allowed: allowed);
      final handler = ShelfphonicAudioHandler(car)..attach(state.account!.player);
      return (state, handler);
    }

    test('starting a book never goes idle on the way, and lists its chapters', () async {
      final (state, handler) = await driving();
      final states = <AudioProcessingState>[];
      handler.playbackState.listen((s) => states.add(s.processingState));
      await pumpEventQueue();
      states.clear();
      await handler.playFromMediaId('book:w1');
      await pumpEventQueue();
      expect(state.account!.player.playing, isTrue);
      expect(states, isNot(contains(AudioProcessingState.idle)));
      expect([for (final item in handler.queue.value) item.title], ['One', 'Two']);
      expect(handler.playbackState.value.queueIndex, 0);

      await handler.skipToQueueItem(1);
      expect(state.account!.player.positionMs, 100000);
      expect(handler.playbackState.value.queueIndex, 1);
      await handler.skipToQueueItem(7);
      expect(state.account!.player.positionMs, 100000);
      await state.account!.player.close();
      expect(handler.queue.value, isEmpty);
    });

    test('a car is not told of chapters while it is turned off', () async {
      final (state, handler) = await driving(allowed: false);
      await handler.playFromMediaId('book:w1');
      expect(state.account!.player.current, isNull);
      expect(handler.playbackState.value.processingState, AudioProcessingState.error);
      expect(handler.playbackState.value.errorMessage, contains('Turn on Android Auto'));
      await handler.play();
      expect(state.account!.player.current, isNull);
      expect(engine.loads, 0);
    });

    test('play with nothing open carries on with the last book', () async {
      shelf.started = [book('w2', 'A Road Less')];
      final (state, handler) = await driving();
      await handler.play();
      expect(state.account!.player.current!.work!.id, 'w2');
    });

    test('without chapters, the wheel buttons skip', () async {
      shelf.books = [
        {...book('w1', 'The Long Road'), 'editions': workJson(chapters: [])['editions']},
      ];
      final (state, handler) = await driving();
      await handler.playFromMediaId('book:w1');
      await handler.skipToNext();
      expect(state.account!.player.positionMs, 30000);
      await handler.skipToPrevious();
      expect(state.account!.player.positionMs, 15000);
      await handler.setSpeed(100);
      expect(state.account!.player.speed, 3);
    });

    test('pause while a book is being looked up stops it starting', () async {
      final (state, handler) = await driving();
      final starting = handler.playFromMediaId('book:w1');
      await handler.pause();
      await starting;
      expect(state.account!.player.current, isNull);
      expect(handler.playbackState.value.processingState, AudioProcessingState.idle);
    });

    test('a car is told when what it listed changes', () async {
      final (state, handler) = await driving();
      var changed = 0;
      handler.subscribeToChildren(rootId).listen((_) => changed++);
      await pumpEventQueue();
      expect(changed, 0);
      state.setCarAllowed(false);
      await pumpEventQueue();
      expect(changed, 1);
      await state.signOut();
      handler.attach(null);
      await pumpEventQueue();
      expect(changed, 2);
    });
  });
}
