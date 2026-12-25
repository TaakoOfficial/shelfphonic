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
import 'package:shelfphonic/api/models.dart';
import 'package:shelfphonic/api/server_address.dart';
import 'package:shelfphonic/data/covers.dart';
import 'package:shelfphonic/data/json_file.dart';
import 'package:shelfphonic/downloads/downloads.dart';
import 'package:shelfphonic/player/media_proxy.dart';
import 'package:shelfphonic/player/player_controller.dart';
import 'package:shelfphonic/progress/progress_sync.dart';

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
  Future<(ApiClient, Network)> phone(String username) async {
    final connection = Network();
    final grant = await signIn(
      connection,
      server,
      username: username,
      password: password,
      userAgent: 'live test',
    );
    final api = ApiClient(
      server: server,
      httpClient: connection,
      refreshToken: grant.refreshToken,
      userAgent: 'live test',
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
    await player.open(NowPlaying(downloads.find(edition.id)!.work, edition), at: 70000);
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
