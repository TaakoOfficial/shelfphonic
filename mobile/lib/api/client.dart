/// The native API, for one signed-in account. See docs/api/README.md.
///
/// No redirect is ever followed. The server only redirects requests that carry no
/// `Authorization` header (docs/decisions/0046-streaming-nodes.md) and every request here
/// carries one, so a redirect is something else's, and credentials must not go after it.
library;

import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:http/http.dart' as http;

import 'errors.dart';
import 'server_address.dart';

const _patience = Duration(seconds: 20);

/// What signing in or refreshing answers with.
class SessionGrant {
  SessionGrant.fromJson(Map<String, dynamic> json)
    : accessToken = json['access_token'] as String,
      expiresIn = json['expires_in'] as int,
      refreshToken = json['refresh_token'] as String,
      user = json['user'] as Map<String, dynamic>;
  final String accessToken;
  final int expiresIn;
  final String refreshToken;
  final Map<String, dynamic> user;
}

/// Sends one request and turns failures of the network into [Unreachable].
Future<http.StreamedResponse> _send(http.Client client, http.BaseRequest request) async {
  request.followRedirects = false;
  try {
    final response = await client.send(request).timeout(_patience);
    if (response.statusCode >= 300 && response.statusCode < 400 && response.statusCode != 304) {
      unawaited(response.stream.listen(null).cancel());
      throw ApiException(
        response.statusCode,
        'redirected',
        'The server sent this request somewhere else, which is not followed. '
            'Check the server address, including whether it is https.',
      );
    }
    return response;
  } on HandshakeException {
    throw Unreachable("The server's HTTPS certificate isn't trusted by this phone.");
  } on SocketException {
    throw Unreachable();
  } on TimeoutException {
    throw Unreachable('The server took too long to answer.');
  } on http.ClientException {
    throw Unreachable();
  }
}

Future<String> _text(http.StreamedResponse response) async {
  try {
    return await response.stream.bytesToString().timeout(_patience);
  } on Exception {
    throw Unreachable('The connection was lost while the server was answering.');
  }
}

/// The server's `{"error": {"code", "message"}}`, or something said about the status.
ApiException errorFrom(int status, String body) {
  try {
    final error = (jsonDecode(body) as Map<String, dynamic>)['error'] as Map<String, dynamic>;
    return ApiException(status, error['code'] as String, error['message'] as String);
  } on Object {
    return ApiException(status, 'http_$status', 'The server answered with error $status.');
  }
}

Object? _json(String body) {
  try {
    return jsonDecode(body);
  } on FormatException {
    throw ApiException(200, 'not_shelfphonic', 'That address did not answer like a Shelfphonic server.');
  }
}

/// Asks, without signing in, whether there is a Shelfphonic server at an address.
Future<void> probeServer(http.Client client, ServerAddress server) async {
  final response = await _send(client, http.Request('GET', server.api('/setup')));
  final body = await _text(response);
  final answer = response.statusCode == 200 ? _json(body) : null;
  if (answer is! Map || answer['needs_setup'] is! bool) {
    throw ApiException(
      response.statusCode,
      'not_shelfphonic',
      'There is no Shelfphonic server at that address.',
    );
  }
  if (answer['needs_setup'] == true) {
    throw ApiException(200, 'needs_setup', 'This server has no account yet. Set it up in a browser first.');
  }
}

/// Signs in with a password, and a code where the account asks for one. The answer to an
/// account with two-step sign-in without a code is the error `code_required`.
Future<SessionGrant> signIn(
  http.Client client,
  ServerAddress server, {
  required String username,
  required String password,
  String? code,
  required String userAgent,
}) async {
  final request = http.Request('POST', server.api('/auth/login'))
    ..headers['content-type'] = 'application/json'
    ..headers['user-agent'] = userAgent
    ..body = jsonEncode({
      'username': username,
      'password': password,
      if (code != null && code.trim().isNotEmpty) 'code': code.trim(),
      'token_delivery': 'body',
    });
  final response = await _send(client, request);
  final body = await _text(response);
  if (response.statusCode != 200) throw errorFrom(response.statusCode, body);
  return SessionGrant.fromJson(_json(body) as Map<String, dynamic>);
}

/// Ends a sign-in on the server. Returns false if the server could not be asked.
Future<bool> revokeSession(http.Client client, ServerAddress server, String refreshToken) async {
  final request = http.Request('POST', server.api('/auth/logout'))
    ..headers['content-type'] = 'application/json'
    ..body = jsonEncode({'refresh_token': refreshToken});
  try {
    final response = await _send(client, request);
    await _text(response);
    return response.statusCode == 204;
  } on ApiException {
    return false;
  } on Unreachable {
    return false;
  }
}

class ApiClient {
  ApiClient({
    required this.server,
    required http.Client httpClient,
    required this._refreshToken,
    required this.userAgent,
    required this.saveRefreshToken,
    required this.onSessionEnded,
    this.onUser,
    DateTime Function()? now,
  }) : _http = httpClient,
       _now = now ?? DateTime.now;

  final ServerAddress server;
  final String userAgent;
  final http.Client _http;
  final DateTime Function() _now;

  /// Called with each new refresh token, and waited for before the access token is used.
  final Future<void> Function(String) saveRefreshToken;
  final void Function() onSessionEnded;

  /// The account as the last refresh described it, with its permissions as they are now.
  final void Function(Map<String, dynamic>)? onUser;

  String _refreshToken;
  String? _access;
  DateTime? _accessUntil;
  Future<void>? _refreshing;
  bool _closed = false;

  String get refreshToken => _refreshToken;

  /// Takes the tokens of a sign-in that was just made.
  void adopt(SessionGrant grant) {
    _access = grant.accessToken;
    _accessUntil = _now().add(Duration(seconds: grant.expiresIn - 30));
  }

  /// After this nothing is sent, so that nothing of a signed-out account is renewed.
  void close() => _closed = true;

  /// Each refresh token works once, so only one exchange runs at a time.
  Future<void> _refresh() => _refreshing ??= _exchange().whenComplete(() => _refreshing = null);

  Future<void> _exchange() async {
    final request = http.Request('POST', server.api('/auth/refresh'))
      ..headers['content-type'] = 'application/json'
      ..headers['user-agent'] = userAgent
      ..body = jsonEncode({'refresh_token': _refreshToken});
    final response = await _send(_http, request);
    final body = await _text(response);
    if (response.statusCode == 401) {
      _end();
      throw SessionEnded();
    }
    if (response.statusCode != 200) throw errorFrom(response.statusCode, body);
    final grant = SessionGrant.fromJson(_json(body) as Map<String, dynamic>);
    if (_closed) {
      // Signed out while this was on its way: the new token must not stay usable.
      unawaited(revokeSession(_http, server, grant.refreshToken));
      throw SessionEnded();
    }
    _refreshToken = grant.refreshToken;
    await saveRefreshToken(grant.refreshToken);
    adopt(grant);
    onUser?.call(grant.user);
  }

  void _end() {
    if (_closed) return;
    _closed = true;
    onSessionEnded();
  }

  /// Sends a request with a current access token and gives the answer as it arrives. An
  /// answer of 401 renews the token once.
  Future<http.StreamedResponse> open(
    String method,
    String path, {
    Map<String, String>? query,
    Map<String, String>? headers,
    Object? json,
  }) async {
    for (var attempt = 0; ; attempt++) {
      if (_closed) throw SessionEnded();
      if (_access == null || !_now().isBefore(_accessUntil!)) await _refresh();
      final used = _access!;
      final request = http.Request(method, server.api(path, query))
        ..headers.addAll(headers ?? const {})
        ..headers['authorization'] = 'Bearer $used'
        ..headers['user-agent'] = userAgent;
      if (json != null) {
        request
          ..headers['content-type'] = 'application/json'
          ..body = jsonEncode(json);
      }
      final response = await _send(_http, request);
      if (response.statusCode != 401 || attempt > 0) return response;
      await _text(response);
      // Another request may have renewed it already.
      if (_access == used) _access = null;
    }
  }

  Future<String> _call(String method, String path, {Map<String, String>? query, Object? json}) async {
    final response = await open(method, path, query: query, json: json);
    final body = await _text(response);
    if (response.statusCode >= 200 && response.statusCode < 300) return body;
    if (response.statusCode == 401) {
      _end();
      throw SessionEnded();
    }
    throw errorFrom(response.statusCode, body);
  }

  Future<Object?> get(String path, [Map<String, String>? query]) async =>
      _json(await _call('GET', path, query: query));

  Future<Object?> put(String path, Object json) async {
    final body = await _call('PUT', path, json: json);
    return body.isEmpty ? null : _json(body);
  }

  Future<void> delete(String path) => _call('DELETE', path);

  /// A whole file held in memory, for covers.
  Future<List<int>> bytes(String path, [Map<String, String>? query]) async {
    final response = await open('GET', path, query: query);
    if (response.statusCode != 200) throw errorFrom(response.statusCode, await _text(response));
    try {
      return await response.stream.toBytes().timeout(_patience);
    } on Exception {
      throw Unreachable('The connection was lost while the server was answering.');
    }
  }
}
