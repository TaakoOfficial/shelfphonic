import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:crypto/crypto.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:shelfphonic/account/vault.dart';
import 'package:shelfphonic/api/client.dart';
import 'package:shelfphonic/api/server_address.dart';
import 'package:shelfphonic/player/engine.dart';

class MemoryVault implements Vault {
  final values = <String, String>{};
  @override
  Future<String?> read(String key) async => values[key];
  @override
  Future<void> write(String key, String value) async => values[key] = value;
  @override
  Future<void> delete(String key) async => values.remove(key);
}

/// Makes no sound; does what a test tells it, and records what it was asked.
class FakeEngine implements PlayerEngine {
  final _changes = StreamController<void>.broadcast();
  final _errors = StreamController<Object>.broadcast();
  List<EngineSource> sources = [];
  EngineState _state = const EngineState();
  double speed = 1;
  int loads = 0;

  /// Set to make loading wait, as a slow server does.
  Future<void>? holding;

  /// What the next [moved] says.
  bool hasMoved = false;

  @override
  Future<bool> moved() async => hasMoved;

  void set({bool? playing, EngineStatus? status, int? index, int? offsetMs, int? durationMs}) {
    _state = EngineState(
      playing: playing ?? _state.playing,
      status: status ?? _state.status,
      index: index ?? _state.index,
      offsetMs: offsetMs ?? _state.offsetMs,
      durationMs: durationMs ?? _state.durationMs,
    );
    _changes.add(null);
  }

  void fail() => _errors.add(Exception('cannot play'));

  @override
  EngineState get state => _state;
  @override
  Stream<void> get changes => _changes.stream;
  @override
  Stream<Object> get errors => _errors.stream;
  @override
  Future<void> load(List<EngineSource> sources, {required int index, required int offsetMs}) async {
    loads++;
    hasMoved = false;
    this.sources = sources;
    if (holding != null) await holding;
    set(status: EngineStatus.ready, index: index, offsetMs: offsetMs);
  }

  @override
  Future<void> play() async => set(playing: true);
  @override
  Future<void> pause() async => set(playing: false);
  @override
  Future<void> seek(int index, int offsetMs) async => set(index: index, offsetMs: offsetMs);
  @override
  Future<void> setSpeed(double speed) async => this.speed = speed;
  @override
  Future<void> stop() async => set(playing: false, status: EngineStatus.idle);
}

http.Response json(Object? body, [int status = 200]) =>
    http.Response(jsonEncode(body), status, headers: {'content-type': 'application/json'});

http.Response failure(int status, String code) => json({
  'error': {'code': code, 'message': 'message for $code'},
}, status);

Map<String, dynamic> me({bool canDownload = true}) => {
  'id': 'u1',
  'username': 'ann',
  'can_download': canDownload,
};

Map<String, dynamic> grant(int n) => {
  'access_token': 'access-$n',
  'expires_in': 900,
  'refresh_token': 'refresh-$n',
  'user': me(),
};

/// What `/auth/login` gives for checking the server later, and the check itself.
const proofKey = {'session_id': 's1', 'key': 'proof-key'};

http.Response proven(http.Request request, [String key = 'proof-key']) {
  final nonce = (jsonDecode(request.body) as Map)['nonce'] as String;
  return json({'proof': Hmac(sha256, utf8.encode(key)).convert(utf8.encode(nonce)).toString()});
}

/// A server that signs in by itself and hands other requests to [answer].
class StandIn {
  StandIn(this.answer);
  FutureOr<http.Response> Function(http.Request) answer;
  final requests = <http.Request>[];
  int refreshes = 0;

  /// Answers to every request with this until set back.
  bool offline = false;

  http.Client get client => MockClient((request) async {
    requests.add(request);
    if (offline) throw http.ClientException('no network');
    if (request.url.path.endsWith('/auth/refresh')) return json(grant(++refreshes));
    return answer(request);
  });

  List<String> get calls => [
    for (final r in requests) '${r.method} ${r.url.path.replaceFirst('/api/v1', '')}',
  ];
}

ApiClient apiFor(
  StandIn server, {
  Future<void> Function(String)? save,
  void Function()? ended,
  DateTime Function()? now,
}) => ApiClient(
  server: ServerAddress.parse('https://books.example.com'),
  httpClient: server.client,
  refreshToken: 'refresh-0',
  userAgent: 'test',
  saveRefreshToken: save ?? (_) async {},
  onSessionEnded: ended ?? () {},
  now: now,
);

Map<String, dynamic> workJson({int files = 2, List<Map<String, dynamic>>? chapters}) => {
  'id': 'w1',
  'library_id': 'l1',
  'title': 'The Long Road',
  'subtitle': null,
  'authors': [
    {'id': 'a1', 'name': 'Ann Author'},
  ],
  'series': <Object>[],
  'kinds': ['audiobook'],
  'cover': null,
  'progress': null,
  'description': 'A book about a road.',
  'editions': [
    {
      'id': 'e1',
      'kind': 'audiobook',
      'status': 'present',
      'narrators': <Object>[],
      'files': [
        for (var i = 1; i <= files; i++)
          {'id': 'f$i', 'name': '$i.mp3', 'format': 'mp3', 'size': 10, 'duration_ms': 100000},
      ],
      'chapters':
          chapters ??
          [
            {'start_ms': 0, 'title': 'One'},
            {'start_ms': 100000, 'title': 'Two'},
          ],
    },
  ],
};

Map<String, dynamic> episodeJson({int? durationMs}) => {
  'id': 'ep1',
  'podcast_id': 'p1',
  'title': 'Road Talk 1',
  'audio_type': 'audio/mpeg',
  'duration_ms': durationMs,
  'published_at': 0,
  'size': 10,
  'download': 'none',
  'progress': null,
};

Map<String, dynamic> episodeDetailJson({int? durationMs}) => {
  'episode': episodeJson(durationMs: durationMs),
  'podcast_title': 'Road Talk',
  'cover': null,
  'notes': [
    {
      'kind': 'paragraph',
      'runs': [
        {'text': 'About '},
        {'text': 'the road.', 'href': 'https://example.com'},
      ],
    },
  ],
};

Directory temporary() => Directory.systemTemp.createTempSync('shelfphonic-test-');
