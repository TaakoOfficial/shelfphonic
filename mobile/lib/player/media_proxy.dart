/// Lets the phone's own player read audio that needs the account's token.
///
/// The player is given an address on this phone. Each request to it is made again to the
/// server with a current `Authorization` header, so a book longer than a token lasts keeps
/// playing, and no redirect is followed (see [ApiClient]). The bytes are passed on only as
/// fast as the player takes them.
library;

import 'dart:async';
import 'dart:io';
import 'dart:math';

import '../api/client.dart';
import '../api/errors.dart';

class MediaProxy {
  MediaProxy._(this._server, this._api) {
    _listen();
  }

  static Future<HttpServer> _bind() => HttpServer.bind(InternetAddress.loopbackIPv4, 0);

  static Future<MediaProxy> start(ApiClient api) async => MediaProxy._(await _bind(), api);

  HttpServer _server;
  final ApiClient _api;
  bool _closed = false;

  void _listen() => _server.listen((request) => unawaited(_serve(request)), onError: (Object _) {});

  /// iOS may take a suspended app's listening socket away. Called before files are loaded,
  /// this listens again, on a new port, if nothing answers.
  Future<void> ensureRunning() async {
    if (_closed) return;
    try {
      (await Socket.connect(
        InternetAddress.loopbackIPv4,
        _server.port,
        timeout: const Duration(seconds: 1),
      )).destroy();
    } on SocketException {
      await _server.close(force: true);
      _server = await _bind();
      _listen();
    }
  }

  /// Other apps on the phone can reach the port. Without this they get nothing.
  final String _secret = _random();

  static String _random() {
    final random = Random.secure();
    return [for (var i = 0; i < 32; i++) random.nextInt(256).toRadixString(16).padLeft(2, '0')].join();
  }

  /// The address of one file. Its ending tells the player what kind of audio it is. With
  /// [converted] it is the server's playlist, whose segments are found beside it.
  Uri urlFor(String fileId, String format, {bool episode = false, bool converted = false}) => Uri(
    scheme: 'http',
    host: InternetAddress.loopbackIPv4.address,
    port: _server.port,
    pathSegments: [
      _secret,
      episode ? 'episodes' : 'files',
      fileId,
      converted ? 'output.m3u8' : 'audio.${format.toLowerCase()}',
    ],
  );

  Future<void> close() {
    _closed = true;
    return _server.close(force: true);
  }

  Future<void> _serve(HttpRequest request) async {
    final response = request.response;
    try {
      final path = request.uri.pathSegments;
      final known =
          path.length == 4 &&
          path[0] == _secret &&
          (path[1] == 'files' || path[1] == 'episodes') &&
          RegExp(r'^[A-Za-z0-9_-]+$').hasMatch(path[2]);
      final part = known && RegExp(r'^(output\.m3u8|(seg|end)-\d+\.ts)$').hasMatch(path[3]);
      if (!known ||
          (!part && !path[3].startsWith('audio.')) ||
          (request.method != 'GET' && request.method != 'HEAD')) {
        response.statusCode = HttpStatus.notFound;
        return;
      }
      final range = request.headers.value(HttpHeaders.rangeHeader);
      final upstream = await _api.open(
        request.method,
        '/${path[1]}/${path[2]}/${part ? 'hls/${path[3]}' : 'stream'}',
        headers: {'range': ?range},
      );
      response.statusCode = upstream.statusCode;
      for (final name in ['content-type', 'content-range', 'accept-ranges']) {
        final value = upstream.headers[name];
        if (value != null) response.headers.set(name, value);
      }
      response.contentLength = upstream.contentLength ?? -1;
      if (request.method == 'HEAD') {
        unawaited(upstream.stream.listen(null).cancel());
      } else {
        await response.addStream(upstream.stream);
      }
    } on SessionEnded {
      _fail(response, HttpStatus.unauthorized);
    } on ApiException catch (error) {
      _fail(response, error.status >= 400 ? error.status : HttpStatus.badGateway);
    } on Unreachable {
      _fail(response, HttpStatus.badGateway);
    } on Exception {
      // Either side hung up. The player asks again from where it got to.
    } finally {
      try {
        await response.close();
      } on Exception {
        // Already gone.
      }
    }
  }

  void _fail(HttpResponse response, int status) {
    try {
      response.statusCode = status;
      response.contentLength = 0;
    } on StateError {
      // The answer had begun.
    }
  }
}
