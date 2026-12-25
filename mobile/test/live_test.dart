/// The app's client against a real server: see scripts/mobile_live_test.py.
library;

import 'dart:convert';
import 'dart:io';

import 'package:crypto/crypto.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/io_client.dart';
import 'package:shelfphonic/account/app_state.dart';
import 'package:shelfphonic/api/client.dart';
import 'package:shelfphonic/api/errors.dart';
import 'package:shelfphonic/api/models.dart' hide Chapter;
import 'package:shelfphonic/api/server_address.dart';
import 'package:shelfphonic/data/covers.dart';
import 'package:shelfphonic/data/json_file.dart';
import 'package:shelfphonic/downloads/downloads.dart';
import 'package:shelfphonic/player/continuation.dart';
import 'package:shelfphonic/player/engine.dart';
import 'package:shelfphonic/player/opener.dart';
import 'package:shelfphonic/player/play_queue.dart';
import 'package:shelfphonic/player/media_proxy.dart';
import 'package:shelfphonic/player/player_controller.dart';
import 'package:shelfphonic/progress/listening_log.dart';
import 'package:shelfphonic/progress/progress_sync.dart';
import 'package:shelfphonic/reader/book.dart';
import 'package:shelfphonic/reader/chapter.dart';
import 'package:shelfphonic/reader/reading_sync.dart';

import 'support.dart';

const password = 'correct horse battery';

/// A phone's connection, which can be lost.
class Network extends http.BaseClient {
  final _inner = IOClient(HttpClient());
  bool lost = false;

  @override
  Future<http.StreamedResponse> send(http.BaseRequest request) {
    if (lost) throw const SocketException('no network');
    return _inner.send(request);
  }
}

/// The code an authenticator app would show.
String totp(String base32) {
  const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567';
  var bits = '';
  for (final letter in base32.replaceAll('=', '').split('')) {
    bits += alphabet.indexOf(letter).toRadixString(2).padLeft(5, '0');
  }
  final key = [for (var i = 0; i + 8 <= bits.length; i += 8) int.parse(bits.substring(i, i + 8), radix: 2)];
  var step = DateTime.now().millisecondsSinceEpoch ~/ 30000;
  final counter = List<int>.filled(8, 0);
  for (var i = 7; i >= 0; i--, step >>= 8) {
    counter[i] = step & 0xff;
  }
  final mac = Hmac(sha1, key).convert(counter).bytes;
  final at = mac.last & 0xf;
  final number = ((mac[at] & 0x7f) << 24) | (mac[at + 1] << 16) | (mac[at + 2] << 8) | mac[at + 3];
  return '${number % 1000000}'.padLeft(6, '0');
}

void main() {
  final url = Platform.environment['SHELFPHONIC_LIVE_URL'];
  final media = Platform.environment['SHELFPHONIC_LIVE_MEDIA'];
  if (url == null || media == null) {
    test('against a real server', () {}, skip: 'run scripts/mobile_live_test.py');
    return;
  }

  final server = ServerAddress.parse(url);
  final network = Network();
  final folders = <Directory>[];
  late String admin;
  late String listenerId;
  late WorkDetail road;
  late WorkDetail night;

  Directory folder() {
    final made = temporary();
    folders.add(made);
    return made;
  }

  Future<Map<String, dynamic>> send(String method, String path, String token, [Object? body]) async {
    final request = http.Request(method, server.api(path))..headers['authorization'] = 'Bearer $token';
    if (body != null) {
      request
        ..headers['content-type'] = 'application/json'
        ..body = jsonEncode(body);
    }
    final response = await http.Response.fromStream(await network._inner.send(request));
    expect(response.statusCode, lessThan(300), reason: '$method $path: ${response.body}');
    if (response.body.isEmpty) return {};
    final decoded = jsonDecode(response.body);
    return decoded is Map<String, dynamic> ? decoded : {'items': decoded};
  }

  /// A phone signed in as someone, with its own connection.
  Future<(ApiClient, Network)> phone(String username, {String userAgent = 'live test'}) async {
    final connection = Network();
    final grant = await signIn(
      connection,
      server,
      username: username,
      password: password,
      userAgent: userAgent,
    );
    final api = ApiClient(
      server: server,
      httpClient: connection,
      refreshToken: grant.refreshToken,
      userAgent: userAgent,
      proof: grant.proof,
      saveRefreshToken: (_) async {},
      onSessionEnded: () {},
    )..adopt(grant);
    return (api, connection);
  }

  File onServer(MediaFile file) =>
      Directory(media)
          .listSync(recursive: true)
          .whereType<File>()
          .firstWhere((f) => f.uri.pathSegments.last == file.name);

  setUpAll(() async {
    final setup = await http.post(
      server.api('/setup'),
      headers: {'content-type': 'application/json'},
      body: jsonEncode({'username': 'admin', 'password': password}),
    );
    admin = (jsonDecode(setup.body) as Map)['access_token'] as String;
    await send('POST', '/libraries', admin, {
      'name': 'Books',
      'paths': [media],
    });
    for (var i = 0; ; i++) {
      final jobs = (await send('GET', '/jobs', admin))['items'] as List;
      if (jobs.isNotEmpty && (jobs.first as Map)['state'] == 'completed') break;
      expect(i, lessThan(600), reason: 'the scan did not finish: $jobs');
      await Future<void>.delayed(const Duration(milliseconds: 100));
    }
    Future<String> account(String name) async =>
        (await send('POST', '/users', admin, {
              'username': name,
              'password': password,
              'role': 'user',
              'can_download': true,
              'can_edit': false,
              'all_libraries': true,
            }))['id']
            as String;
    listenerId = await account('listener');
    await account('careful');
  });

  tearDownAll(() {
    for (final made in folders) {
      made.deleteSync(recursive: true);
    }
  });

  test('the address is recognised, and two-step sign-in asks for a code', () async {
    expect(server.transport, Transport.localPlain);
    await probeServer(network, server);

    final (api, _) = await phone('careful');
    final token =
        (jsonDecode(
              (await http.post(
                server.api('/auth/login'),
                headers: {'content-type': 'application/json'},
                body: jsonEncode({'username': 'careful', 'password': password}),
              )).body,
            ) as Map)['access_token']
            as String;
    final secret =
        (await send('POST', '/auth/two-factor/setup', token, {'password': password}))['secret'] as String;
    final used = totp(secret);
    await send('POST', '/auth/two-factor/confirm', token, {'code': used});
    api.close();

    Future<SessionGrant> attempt([String? code, String secretWord = password]) => signIn(
      network,
      server,
      username: 'careful',
      password: secretWord,
      code: code,
      userAgent: 'live test',
    );
    await expectLater(
      attempt(null, 'wrong password'),
      throwsA(isA<ApiException>().having((e) => e.status, 'status', 401)),
    );
    await expectLater(attempt(), throwsA(isA<ApiException>().having((e) => e.code, 'code', 'code_required')));
    // A code works once, so wait for the next.
    while (totp(secret) == used) {
      await Future<void>.delayed(const Duration(milliseconds: 500));
    }
    expect((await attempt(totp(secret))).user['username'], 'careful');
  }, timeout: const Timeout(Duration(minutes: 2)));

  test('libraries, books, search, details and covers', () async {
    final (api, _) = await phone('listener');
    final libraries = [
      for (final l in await api.get('/libraries') as List) Library.fromJson(l as Map<String, dynamic>),
    ];
    expect(libraries.single.name, 'Books');

    Future<List<WorkSummary>> works(Map<String, String> query) async =>
        WorkPage.fromJson(await api.get('/works', query) as Map<String, dynamic>).items;
    final all = await works({});
    // The server sorts titles without their article.
    expect(all.map((w) => w.title), ['The Long Road', 'Night Train']);
    expect((await works({'q': 'long ro'})).single.title, 'The Long Road');
    expect(
      await works({'progress': 'started', 'kind': 'audiobook', 'sort': 'listened', 'order': 'desc'}),
      isEmpty,
    );

    Future<WorkDetail> detail(String title) async => WorkDetail.fromJson(
      await api.get('/works/${all.firstWhere((w) => w.title == title).id}') as Map<String, dynamic>,
    );
    road = await detail('The Long Road');
    night = await detail('Night Train');
    expect(road.playable.single.tracks.map((f) => f.name), ['01.mp3', '02.mp3']);
    expect(road.playable.single.durationMs, closeTo(120000, 500));
    expect(night.playable.single.chapters.map((c) => c.title), ['Departure', 'Arrival']);

    final cover = await Covers(api: api, directory: folder()).file(road.summary);
    expect(cover!.lengthSync(), greaterThan(500));
  });

  test('the player reads audio through the loopback proxy', () async {
    final (api, connection) = await phone('listener');
    final proxy = await MediaProxy.start(api);
    final player = HttpClient();
    addTearDown(() async {
      player.close(force: true);
      await proxy.close();
    });
    final file = road.playable.single.tracks.first;
    final bytes = onServer(file).readAsBytesSync();

    Future<(HttpClientResponse, List<int>)> read(Uri uri, [String? range]) async {
      final request = await player.getUrl(uri);
      if (range != null) request.headers.set('range', range);
      final response = await request.close();
      return (response, [for (final chunk in await response.toList()) ...chunk]);
    }

    final url = proxy.urlFor(file.id, file.format);
    final (whole, all) = await read(url);
    expect(whole.statusCode, 200);
    expect(whole.headers.contentType!.mimeType, 'audio/mpeg');
    expect(all, bytes);

    final (part, some) = await read(url, 'bytes=100-199');
    expect(part.statusCode, 206);
    expect(part.headers.value('content-range'), 'bytes 100-199/${bytes.length}');
    expect(some, bytes.sublist(100, 200));

    final (guessed, nothing) = await read(url.replace(pathSegments: ['0' * 64, file.id, 'audio.mp3']));
    expect(guessed.statusCode, 404);
    expect(nothing, isEmpty);

    // A player that hangs up half way through is not the end of the proxy.
    final request = await player.getUrl(url);
    final response = await request.close();
    await response.first;
    (await read(url, 'bytes=0-9')).$2;

    // Converted by the server: a playlist, and segments found beside it.
    final playlist = proxy.urlFor(file.id, 'ogg', converted: true);
    final (listed, text) = await read(playlist);
    expect(listed.statusCode, 200);
    final names = utf8.decode(text).split('\n').where((line) => line.endsWith('.ts')).toList();
    expect(names, hasLength(6), reason: 'a minute, ten seconds at a time');
    final (segment, packets) = await read(playlist.resolve(names[1]));
    expect((segment.statusCode, segment.headers.contentType!.mimeType), (200, 'video/mp2t'));
    expect((packets.length % 188, packets.first), (0, 0x47));
    expect((await read(playlist.resolve('other.ts'))).$1.statusCode, 404);

    connection.lost = true;
    expect((await read(url)).$1.statusCode, 502);
  });

  test('offline progress is sent later, and never replaces something newer', () async {
    final (first, firstNetwork) = await phone('listener');
    final (second, _) = await phone('listener');
    final edition = road.playable.single.id;
    ProgressSync sync(ApiClient api) =>
        ProgressSync(api: api, file: JsonFile(File('${folder().path}/progress.json')));
    final a = sync(first);
    final b = sync(second);

    firstNetwork.lost = true;
    await a.record(edition, 5000);
    expect(a.pendingCount, 1);
    await Future<void>.delayed(const Duration(milliseconds: 1500));
    await b.record(edition, 40000);
    firstNetwork.lost = false;
    // The first phone reconnects with its older position.
    expect((await a.latest(edition))!.positionMs, 40000);
    expect(a.pendingCount, 0);
    expect((await b.latest(edition))!.positionMs, 40000);

    // Going back counts when it is the newer thing done, connection or not.
    firstNetwork.lost = true;
    await a.record(edition, 1000);
    firstNetwork.lost = false;
    await a.flush();
    expect((await b.latest(edition))!.positionMs, 1000);
  });

  test('a download stops, carries on, plays without a network, and goes with the permission', () async {
    final (api, connection) = await phone('listener');
    final home = folder();
    final downloads = Downloads(api: api, directory: home);
    final edition = road.playable.single;

    // As left by a download that broke off: half of the first file, with the server's tag.
    final first = edition.tracks.first;
    final bytes = onServer(first).readAsBytesSync();
    final head = await api.open('GET', '/files/${first.id}/content', headers: {'range': 'bytes=0-0'});
    await head.stream.drain<void>();
    Directory('${home.path}/books/${edition.id}').createSync(recursive: true);
    final part = '${home.path}/books/${edition.id}/${first.id}';
    File('$part.part').writeAsBytesSync(bytes.sublist(0, bytes.length ~/ 2));
    File('$part.etag').writeAsStringSync(head.headers['etag']!);

    connection.lost = true;
    await downloads.download(road, edition.id);
    expect(downloads.errors[edition.id], isNotNull);
    expect(downloads.find(edition.id)!.complete, isFalse);

    connection.lost = false;
    await downloads.download(road, edition.id);
    expect(downloads.errors, isEmpty);
    expect(downloads.find(edition.id)!.complete, isTrue);
    for (final file in edition.tracks) {
      expect(downloads.fileFor(edition.id, file.id)!.readAsBytesSync(), onServer(file).readAsBytesSync());
    }

    // Without a network the book opens from the phone.
    connection.lost = true;
    final engine = FakeEngine();
    final player = PlayerController(
      engine: engine,
      api: api,
      progress: ProgressSync(api: api, file: JsonFile(File('${home.path}/progress.json'))),
      downloads: Downloads(api: api, directory: home),
      ticking: false,
    );
    await player.open(NowPlaying(downloads.find(edition.id)!.work!, edition), at: 70000);
    await pumpEventQueue();
    expect(engine.sources.map((s) => s.local?.existsSync()), [true, true]);
    expect((engine.state.index, engine.state.playing), (1, true));
    expect(player.error, isNull);
    await player.close();
    player.dispose();

    connection.lost = false;
    expect(await downloads.checkAccess(), isEmpty);
    await send('PATCH', '/users/$listenerId', admin, {'can_download': false});
    addTearDown(() => send('PATCH', '/users/$listenerId', admin, {'can_download': true}));
    expect(await downloads.checkAccess(), ['The Long Road']);
    expect(downloads.all(), isEmpty);
    expect(Directory('${home.path}/books/${edition.id}').existsSync(), isFalse);

    await downloads.download(road, edition.id);
    expect(downloads.errors[edition.id], 'Your account may not download files.');
  });

  test('listening heard offline is counted once in the history and statistics', () async {
    final (api, connection) = await phone('listener', userAgent: 'Shelfphonic mobile (android)');
    final edition = road.playable.single.id;
    var now = DateTime.now().subtract(const Duration(minutes: 1));
    final file = JsonFile(File('${folder().path}/listening.json'));
    final log = ListeningLog(api: api, file: file, now: () => now);
    connection.lost = true;
    log.start();
    for (var second = 1; second <= 4; second++) {
      now = now.add(const Duration(seconds: 1));
      log.count(edition, episode: false, positionMs: second * 1000);
    }
    await log.save();
    expect(log.pendingCount, 1);

    connection.lost = false;
    final kept = file.read();
    await log.flush();
    expect(log.pendingCount, 0);
    // The answer was lost on the way, say: the same report goes again.
    file.write(kept);
    await log.flush();

    final history = await api.get('/listening') as Map<String, dynamic>;
    final sessions = history['sessions'] as List;
    expect(sessions.map((s) => (s as Map)['listened_ms']), [4000]);
    expect((sessions.single['client'], sessions.single['device']), ('Shelfphonic mobile', 'Android'));
    expect(history['days'], [
      {'day': localDay(now), 'listened_ms': 4000},
    ]);
    final statistics = await api.get('/statistics', {'today': localDay(now)}) as Map<String, dynamic>;
    expect(jsonEncode(statistics), contains('4000'));
  });

  test('bookmarks are kept one to a second, named again, and deleted', () async {
    final (api, _) = await phone('listener');
    final path = '/editions/${road.playable.single.id}/bookmarks';
    Future<List<(int, String)>> marks() async => [
      for (final item in await api.get(path) as List)
        (Bookmark.fromJson(item as Map<String, dynamic>).seconds, Bookmark.fromJson(item).title),
    ];
    await api.put('$path/75', {'title': 'Later'});
    await api.put('$path/12', {'title': '  A bridge  '});
    await api.put('$path/75', {'title': ''});
    expect(await marks(), [(12, 'A bridge'), (75, '')]);
    await api.delete('$path/12');
    expect(await marks(), [(75, '')]);
  });

  test('playlists are made, played through and reordered; the queue comes first', () async {
    final (api, _) = await phone('listener');
    final (roadId, nightId) = (road.playable.single.id, night.playable.single.id);
    final made = BookList.fromJson(
      await api.post('/lists', {
        'library_id': road.summary.libraryId,
        'kind': 'playlist',
        'name': 'Trip',
        'edition_ids': [roadId],
      }) as Map<String, dynamic>,
    );
    var trip = BookList.fromJson(
      await api.post('/lists/${made.id}/items', {
        'edition_ids': [nightId],
      }) as Map<String, dynamic>,
    );
    expect(trip.entries.map((e) => (e.editionId, e.playable)), [(roadId, true), (nightId, true)]);
    trip = BookList.fromJson(
      await api.patch('/lists/${made.id}', {
        'edition_ids': [nightId, roadId],
      }) as Map<String, dynamic>,
    );
    expect(trip.editionIds, [nightId, roadId]);
    final found = await api.get('/lists', {'library': road.summary.libraryId!}) as List;
    expect(BookList.fromJson(found.single as Map<String, dynamic>).name, 'Trip');

    final home = folder();
    final downloads = Downloads(api: api, directory: home);
    final engine = FakeEngine();
    final player = PlayerController(
      engine: engine,
      api: api,
      progress: ProgressSync(api: api, file: JsonFile(File('${home.path}/progress.json'))),
      downloads: downloads,
      ticking: false,
    );
    final queue = PlayQueue(JsonFile(File('${home.path}/queue.json')));
    final continuation = Continuation(
      player: player,
      queue: queue,
      opener: Opener(
        api: api,
        downloads: downloads,
        covers: Covers(api: api, directory: home),
      ),
      downloads: downloads,
      series: () => true,
      ticking: false,
    );
    Future<void> finish() async {
      engine.set(status: EngineStatus.completed);
      for (var i = 0; i < 200 && (player.current?.id != roadId || player.loading); i++) {
        await Future<void>.delayed(const Duration(milliseconds: 20));
      }
    }

    await continuation.playList([
      (workId: night.id, editionId: nightId),
      (workId: road.id, editionId: roadId),
    ], 0);
    await pumpEventQueue();
    expect(player.current!.title, 'Night Train');
    queue.add(QueueItem(episode: false, id: roadId, page: road.id, title: 'The Long Road', by: ''));
    await finish();
    expect(player.current!.id, roadId);
    expect(queue.items, isEmpty);
    await player.close();
    continuation.dispose();
    player.dispose();

    await api.delete('/lists/${made.id}/items/$nightId');
    await api.delete('/lists/${made.id}');
    expect(await api.get('/lists'), isEmpty);
  });

  test('a podcast is browsed, played, finished, counted, and downloaded', () async {
    final sound = onServer(road.playable.single.tracks.first).readAsBytesSync();
    final feed = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    addTearDown(() => feed.close(force: true));
    final at = 'http://127.0.0.1:${feed.port}';
    feed.listen((request) async {
      if (request.uri.path == '/feed.xml') {
        String item(int number) =>
            '<item><title>Episode $number</title><guid>g$number</guid>'
            '<pubDate>Mon, 0$number Jun 2026 10:00:00 GMT</pubDate>'
            '<description>&lt;p&gt;Notes $number.&lt;/p&gt;</description>'
            '<enclosure url="$at/$number.mp3" type="audio/mpeg" length="${sound.length}"/></item>';
        request.response.headers.contentType = ContentType('application', 'rss+xml');
        request.response.write(
          '<?xml version="1.0"?><rss version="2.0"><channel><title>Road Talk</title>'
          '${item(1)}${item(2)}</channel></rss>',
        );
      } else {
        request.response.headers.contentType = ContentType('audio', 'mpeg');
        request.response.contentLength = sound.length;
        request.response.add(sound);
      }
      await request.response.close();
    });
    final added = await send('POST', '/podcasts', admin, {'feed_url': '$at/feed.xml'});

    final (api, connection) = await phone('listener', userAgent: 'Shelfphonic mobile (ios)');
    final podcasts = [
      for (final p in await api.get('/podcasts') as List) Podcast.fromJson(p as Map<String, dynamic>),
    ];
    expect(podcasts.map((p) => (p.title, p.episodeCount)), [('Road Talk', 2)]);
    final page = PodcastDetail.fromJson(
      await api.get('/podcasts/${added['id']}', {'page': '0'}) as Map<String, dynamic>,
    );
    expect(page.episodes.map((e) => e.title), ['Episode 2', 'Episode 1']);
    expect(page.more, isFalse);

    final home = folder();
    final downloads = Downloads(api: api, directory: home);
    final covers = Covers(api: api, directory: home);
    final progress = ProgressSync(api: api, file: JsonFile(File('${home.path}/progress.json')));
    var now = DateTime.now().subtract(const Duration(minutes: 1));
    final listening = ListeningLog(
      api: api,
      file: JsonFile(File('${home.path}/listening.json')),
      now: () => now,
    );
    final engine = FakeEngine();
    final player = PlayerController(
      engine: engine,
      api: api,
      progress: progress,
      downloads: downloads,
      listening: listening,
      ticking: false,
    );
    addTearDown(() async {
      await player.close();
      player.dispose();
    });
    final opener = Opener(api: api, downloads: downloads, covers: covers);
    final first = page.episodes.last;
    final opened = await opener.episode(first.id);
    expect(opened.episode!.notes.single.text, 'Notes 1.');
    await player.open(opened);
    await pumpEventQueue();
    expect(engine.sources.single.episode, isTrue);

    // The proxy gives the player this episode.
    final proxy = await MediaProxy.start(api);
    final client = HttpClient();
    addTearDown(() async {
      client.close(force: true);
      await proxy.close();
    });
    final request = await client.getUrl(proxy.urlFor(first.id, first.format, episode: true));
    final answer = await request.close();
    expect(answer.statusCode, 200);
    expect([for (final chunk in await answer.toList()) ...chunk], sound);

    engine.set(durationMs: 60000);
    for (var second = 1; second <= 4; second++) {
      now = now.add(const Duration(seconds: 1));
      engine.set(offsetMs: second * 5000);
      await pumpEventQueue();
    }
    await player.pause();
    await progress.flush();
    await listening.flush();
    final saved = await api.get('/episodes/${first.id}/progress') as Map<String, dynamic>;
    expect(saved['position_ms'], 20000);
    final started = await api.get('/podcasts/continue') as List;
    expect(started.map((e) => EpisodeDetail.fromJson(e as Map<String, dynamic>).episode.id), [first.id]);
    final history = await api.get('/listening') as Map<String, dynamic>;
    expect(
      (history['sessions'] as List).any((s) => (s as Map)['episode'] != null && s['device'] == 'iOS'),
      isTrue,
    );

    await player.play();
    engine.set(status: EngineStatus.completed, offsetMs: 60000);
    // The place is written down and then sent, after the engine has been told to pause.
    Map<String, dynamic>? marked;
    for (var i = 0; i < 100 && marked?['finished'] != true; i++) {
      await Future<void>.delayed(const Duration(milliseconds: 20));
      await progress.flush();
      marked = await api.get('/episodes/${first.id}/progress') as Map<String, dynamic>;
    }
    final done = await api.get('/episodes/${first.id}/progress') as Map<String, dynamic>;
    expect(done['finished'], isTrue);

    final second = await opener.episode(page.episodes.first.id);
    await downloads.downloadEpisode(second.episode!);
    expect(downloads.errors, isEmpty);
    expect(downloads.find(second.id)!.complete, isTrue);
    expect(downloads.fileFor(second.id, second.id)!.readAsBytesSync(), sound);
    connection.lost = true;
    final offline = await opener.episode(second.id);
    expect(offline.title, 'Episode 2');
    await player.open(offline);
    await pumpEventQueue();
    expect(engine.sources.single.local!.existsSync(), isTrue);
    expect(player.error, isNull);

    connection.lost = false;
    final listener = '/users/$listenerId';
    await send('PATCH', listener, admin, {'can_download': false});
    addTearDown(() => send('PATCH', listener, admin, {'can_download': true}));
    expect(await downloads.checkAccess(), ['Episode 2']);
    expect(downloads.all(), isEmpty);
  });

  test('ebooks are read, their places saved, and kept for reading without a network', () async {
    final library = await send('POST', '/libraries', admin, {
      'name': 'Ebooks',
      'paths': [Platform.environment['SHELFPHONIC_LIVE_EBOOKS']!],
    });
    final (api, connection) = await phone('listener');
    var works = <WorkDetail>[];
    for (var i = 0; works.length < 3; i++) {
      expect(i, lessThan(600), reason: 'the scan did not finish');
      await Future<void>.delayed(const Duration(milliseconds: 100));
      final page = WorkPage.fromJson(
        await api.get('/works', {'library': library['id'] as String}) as Map<String, dynamic>,
      );
      works = [
        for (final work in page.items)
          WorkDetail.fromJson(await api.get('/works/${work.id}') as Map<String, dynamic>),
      ];
    }
    WorkDetail named(String title) => works.firstWhere((w) => w.summary.title == title);
    final home = folder();
    final downloads = Downloads(api: api, directory: home);
    BookSource source(String edition) =>
        BookSource(api: api, editionId: edition, kept: (part) => downloads.fileFor(edition, part));

    final epub = named('Paper Road').readable.single;
    final outline = await source(epub.id).outline();
    expect((outline.format, outline.chapters.length), ('epub', 2));
    final chapter = parseChapter(
      utf8.decode(await source(epub.id).resource(outline.chapters.last.path)),
      outline.chapters.last.path,
    );
    expect(chapter.blocks.map((b) => b.text).take(2), ['Second', 'The road went on.']);
    final picture = await source(epub.id).resource(chapter.images.single);
    expect(picture.sublist(1, 4), utf8.encode('PNG'));

    final reading = ReadingSync(api: api, file: JsonFile(File('${home.path}/reading.json')));
    connection.lost = true;
    await reading.record(epub.id, '1:7', 0.5);
    expect(reading.pendingCount, 1);
    connection.lost = false;
    await reading.flush();
    expect(reading.pendingCount, 0);
    final saved = await api.get('/editions/${epub.id}/reading') as Map<String, dynamic>;
    expect((saved['location'], saved['fraction']), ('1:7', 0.5));

    for (final title in ['Paper Road', 'Panels', 'Leaflet']) {
      final work = named(title);
      await downloads.download(work, work.readable.single.id);
      expect(downloads.errors, isEmpty, reason: title);
      expect(downloads.find(work.readable.single.id)!.complete, isTrue, reason: title);
    }
    connection.lost = true;
    expect((await source(epub.id).outline()).chapters.length, 2);
    expect(await source(epub.id).resource(chapter.images.single), picture);
    final comic = named('Panels').readable.single.id;
    expect((await source(comic).outline()).pages, 3);
    expect((await source(comic).page(3)).sublist(1, 4), utf8.encode('PNG'));
    final pdf = named('Leaflet').readable.single.id;
    expect((await source(pdf).outline()).format, 'pdf');
    final file = await source(pdf).file(File('${home.path}/scratch.pdf'));
    expect(utf8.decode(file.readAsBytesSync().sublist(0, 5)), '%PDF-');

    connection.lost = false;
    final listener = '/users/$listenerId';
    await send('PATCH', listener, admin, {'can_download': false});
    addTearDown(() => send('PATCH', listener, admin, {'can_download': true}));
    expect((await downloads.checkAccess()).toSet(), {'Paper Road', 'Panels', 'Leaflet'});
  });

  test('signing out revokes, and a sign-in revoked elsewhere ends here', () async {
    final vault = MemoryVault();
    final state = AppState(
      vault: vault,
      httpClient: Network(),
      directory: folder(),
      userAgent: 'live test',
      periodic: false,
      engineFor: (_) async => (engine: FakeEngine(), close: () async {}),
    );
    Future<void> signInAgain() => state.signInTo(server, username: 'listener', password: password);
    Future<int> refreshWith(String token) async => (await http.post(
      server.api('/auth/refresh'),
      headers: {'content-type': 'application/json'},
      body: jsonEncode({'refresh_token': token}),
    )).statusCode;

    await signInAgain();
    await state.account!.api.get('/auth/me');
    final token = state.account!.api.refreshToken;
    await state.signOut();
    expect(vault.values, isEmpty);
    expect(await refreshWith(token), 401);

    await signInAgain();
    final sessions = (await send('GET', '/auth/sessions', admin))['items'] as List;
    expect(sessions, isNotEmpty);
    // The account's owner ends the phone's sign-in from somewhere else.
    final (other, _) = await phone('listener');
    for (final session in await other.get('/auth/sessions') as List) {
      if ((session as Map)['current'] != true) await other.delete('/auth/sessions/${session['id']}');
    }
    // This server has no https, so it shows who it is, and its refusal is not taken as final.
    await expectLater(state.account!.api.get('/auth/me'), throwsA(isA<Unconfirmed>()));
    expect(state.account!.api.doubt, contains('did not accept'));
    expect(vault.values, contains('session'));
    await state.signInAgain();
    expect(state.account, isNull);
    expect(vault.values.keys, ['revoke']);
    // The real server showed who it is, so the old token can be handed back to it.
    await state.restore();
    for (var i = 0; vault.values.isNotEmpty && i < 100; i++) {
      await Future<void>.delayed(const Duration(milliseconds: 50));
    }
    expect(vault.values, isEmpty);
  });
}
