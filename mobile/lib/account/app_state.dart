/// Who is signed in, and everything that belongs to that account.
library;

import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:crypto/crypto.dart';
import 'package:flutter/foundation.dart';
import 'package:http/http.dart' as http;

import '../api/client.dart';
import '../api/errors.dart';
import '../api/models.dart';
import '../api/server_address.dart';
import '../car/car_art.dart';
import '../data/covers.dart';
import '../data/json_file.dart';
import '../downloads/downloads.dart';
import '../player/continuation.dart';
import '../player/opener.dart';
import '../player/play_queue.dart';
import '../player/engine.dart';
import '../player/player_controller.dart';
import '../progress/listening_log.dart';
import '../progress/progress_sync.dart';
import '../reader/reading_sync.dart';
import 'vault.dart';

const _sessionKey = 'session';
const _revokeKey = 'revoke';

/// What plays sound for one account, and how to let go of it.
typedef EngineHandle = ({PlayerEngine engine, Future<void> Function() close});

class Account {
  Account({
    required this.server,
    required this.me,
    required this.api,
    required this.progress,
    required this.listening,
    required this.reading,
    required this.downloads,
    required this.covers,
    required this.player,
    required this.queue,
    required this.continuation,
    required this.directory,
    required this.closeEngine,
  });
  final ServerAddress server;
  Me me;
  final ApiClient api;
  final ProgressSync progress;
  final ListeningLog listening;
  final ReadingSync reading;
  final Downloads downloads;
  final Covers covers;
  final PlayerController player;
  final PlayQueue queue;
  final Continuation continuation;
  final Directory directory;
  final Future<void> Function() closeEngine;
  Timer? timer;

  Future<void> close() async {
    timer?.cancel();
    api.close();
    // Nothing may be writing into the account's folder once this returns.
    await downloads.close();
    continuation.dispose();
    player.dispose();
    await closeEngine();
  }
}

class AppState extends ChangeNotifier {
  AppState({
    required this.vault,
    required this.httpClient,
    required this.directory,
    required this.engineFor,
    required this.userAgent,
    this.onAccount,
    this.periodic = true,
  });

  final Vault vault;
  final http.Client httpClient;
  final Directory directory;
  final Future<EngineHandle> Function(ApiClient) engineFor;
  final String userAgent;

  /// Told of each account's player, for the lock screen.
  final void Function(PlayerController?)? onAccount;

  /// Whether to run timers: the player's tick, and trying again every minute to send what
  /// is waiting. Off in tests.
  final bool periodic;

  Account? _account;
  bool _restoring = true;
  final _restored = Completer<void>();

  /// Something to tell the person once, such as why they were signed out.
  String? notice;

  /// Why the saved sign-in could not be opened just now. It is still there.
  String? restoreError;

  /// The last account being put away.
  Future<void>? _closing;

  /// One change to the list of revocations at a time.
  Future<void>? _listing;

  Account? get account => _account;
  bool get restoring => _restoring;

  /// Done once the saved sign-in has been opened, or found not to open. A car may ask for
  /// the books before then.
  Future<void> get restored => _restored.future;

  /// The covers copied out for the car.
  Directory get carArt => Directory('${directory.path}/$carArtFolder');

  /// Whether this account's books may be listed to Android Auto, and with it to any app on
  /// the phone. Off until the person turns it on.
  bool get carAllowed => _account != null && _settings.read()['car'] == _account!.me.id;

  void setCarAllowed(bool allowed) {
    final account = _account;
    if (account == null) return;
    _settings.write({..._settings.read(), 'car': allowed ? account.me.id : null});
    if (!allowed) _removeCarArt();
    notifyListeners();
  }

  void _removeCarArt() {
    try {
      if (carArt.existsSync()) carArt.deleteSync(recursive: true);
    } on FileSystemException {
      // Tried again when the account next leaves or the app starts signed out.
    }
  }

  /// Whether the next book of a series starts by itself. On unless turned off.
  bool get seriesAutoplay => _settings.read()['series'] != false;

  /// Whether listening resumes a little before where it stopped. On unless turned off.
  bool get stepBack => _settings.read()['rewind'] != false;

  void setSeriesAutoplay(bool on) => _choose('series', on);

  void setStepBack(bool on) => _choose('rewind', on);

  void _choose(String name, bool on) {
    _settings.write({..._settings.read(), name: on});
    notifyListeners();
  }

  Directory get _accounts => Directory('${directory.path}/accounts');

  JsonFile get _settings => JsonFile(File('${directory.path}/settings.json'));

  /// One folder for each account, whatever address it is reached by: the server gives each
  /// account a random identifier of its own, which is the same at all of them.
  Directory _directoryOf(String userId) =>
      Directory('${_accounts.path}/${sha256.convert(utf8.encode(userId)).toString().substring(0, 32)}');

  static String _name(FileSystemEntity entry) => entry.uri.pathSegments.lastWhere((s) => s.isNotEmpty);

  /// Signs in again from what was kept, without needing the server. What was kept is deleted
  /// only if it can't be read as a sign-in: a locked key store or a full disk may pass.
  Future<void> restore() async {
    _restoring = true;
    restoreError = null;
    notifyListeners();
    try {
      final kept = await vault.read(_sessionKey);
      if (kept != null) {
        ({ServerAddress server, Map<String, dynamic> user, String token, ServerProof? proof})? saved;
        try {
          final session = jsonDecode(kept) as Map<String, dynamic>;
          final proof = session['proof'] as Map<String, dynamic>?;
          Me.fromJson(session['user'] as Map<String, dynamic>);
          saved = (
            server: ServerAddress.parse(session['server'] as String),
            user: session['user'] as Map<String, dynamic>,
            token: session['refresh_token'] as String,
            proof: proof == null ? null : ServerProof.fromJson(proof),
          );
        } on FormatException {
          saved = null;
        } on TypeError {
          saved = null;
        }
        if (saved == null) {
          notice = 'The saved sign-in could not be read. Sign in again.';
          await vault.delete(_sessionKey);
        } else {
          await _open(saved.server, saved.user, saved.token, saved.proof);
        }
      }
    } on Object {
      restoreError = "Your saved sign-in couldn't be opened just now. It has not been removed.";
    } finally {
      _restoring = false;
      if (_account == null) _removeCarArt();
      if (!_restored.isCompleted) _restored.complete();
      notifyListeners();
    }
    unawaited(sync());
    unawaited(_revokePending());
  }

  /// Leaves a sign-in that can't be opened for the sign-in screen. Signing in replaces it.
  void abandonRestore() {
    restoreError = null;
    notifyListeners();
  }

  Future<void> _keep(
    ServerAddress server,
    Map<String, dynamic> user,
    String refreshToken,
    ServerProof? proof,
  ) => vault.write(
    _sessionKey,
    jsonEncode({
      'server': server.toString(),
      'user': user,
      'refresh_token': refreshToken,
      'proof': proof?.toJson(),
    }),
  );

  Future<Account> _open(
    ServerAddress server,
    Map<String, dynamic> user,
    String refreshToken,
    ServerProof? proof,
  ) async {
    final me = Me.fromJson(user);
    final home = _directoryOf(me.id)..createSync(recursive: true);
    var current = user;
    late final Account account;
    late final ApiClient api;
    api = ApiClient(
      server: server,
      httpClient: httpClient,
      refreshToken: refreshToken,
      userAgent: userAgent,
      proof: proof,
      onDoubt: notifyListeners,
      saveRefreshToken: (token) => _keep(server, current, token, proof),
      onSessionEnded: () => unawaited(_sessionEnded(account)),
      onUser: (user) {
        current = user;
        account.me = Me.fromJson(user);
        unawaited(_keep(server, user, api.refreshToken, proof));
        notifyListeners();
      },
    );
    final progress = ProgressSync(api: api, file: JsonFile(File('${home.path}/progress.json')));
    final listening = ListeningLog(api: api, file: JsonFile(File('${home.path}/listening.json')));
    final reading = ReadingSync(api: api, file: JsonFile(File('${home.path}/reading.json')));
    final downloads = Downloads(api: api, directory: home, onBook: reading.latest);
    // A book left behind from being read without a connection to keep it.
    final scratch = Directory('${home.path}/reading');
    if (scratch.existsSync()) scratch.deleteSync(recursive: true);
    final handle = await engineFor(api);
    final speed = (_settings.read()['speed'] as num?)?.toDouble() ?? 1;
    final covers = Covers(api: api, directory: Directory('${home.path}/covers'));
    final queue = PlayQueue(JsonFile(File('${home.path}/queue.json')));
    final player = PlayerController(
      engine: handle.engine,
      progress: progress,
      api: api,
      downloads: downloads,
      listening: listening,
      speed: speed,
      ticking: periodic,
      rewind: () => stepBack,
      onSpeed: (speed) => _settings.write({..._settings.read(), 'speed': speed}),
    );
    account = Account(
      server: server,
      me: me,
      api: api,
      progress: progress,
      listening: listening,
      reading: reading,
      downloads: downloads,
      covers: covers,
      player: player,
      queue: queue,
      continuation: Continuation(
        player: player,
        queue: queue,
        opener: Opener(api: api, downloads: downloads, covers: covers),
        downloads: downloads,
        series: () => seriesAutoplay,
        ticking: periodic,
      ),
      directory: home,
      closeEngine: handle.close,
    );
    if (periodic) {
      account.timer = Timer.periodic(const Duration(minutes: 1), (_) {
        unawaited(progress.flush());
        unawaited(listening.flush());
        unawaited(reading.flush());
      });
    }
    _account = account;
    onAccount?.call(account.player);
    return account;
  }

  /// Signs in. Errors are [ApiException] or [Unreachable]; `code_required` asks for the
  /// second step.
  Future<void> signInTo(
    ServerAddress server, {
    required String username,
    required String password,
    String? code,
  }) async {
    if (server.transport == Transport.refused) {
      throw ApiException(
        0,
        'insecure',
        'This address is not https, so your password would be sent in the open.',
      );
    }
    final grant = await signIn(
      httpClient,
      server,
      username: username,
      password: password,
      code: code,
      userAgent: userAgent,
    );
    if (server.transport == Transport.localPlain && grant.proof == null) {
      throw ApiException(
        0,
        'server_too_old',
        'This server is too old for the app to use it without https. Update the server.',
      );
    }
    final home = _directoryOf(Me.fromJson(grant.user).id);
    await _closing;
    // Copies belong to one account: another one signing in removes them.
    if (_accounts.existsSync()) {
      for (final other in _accounts.listSync()) {
        if (_name(other) != _name(home)) other.deleteSync(recursive: true);
      }
    }
    _removeCarArt();
    await _keep(server, grant.user, grant.refreshToken, grant.proof);
    final account = await _open(server, grant.user, grant.refreshToken, grant.proof);
    account.api.adopt(grant);
    notice = null;
    restoreError = null;
    notifyListeners();
    unawaited(sync());
    unawaited(_revokePending());
  }

  /// Sends what is waiting and checks that kept books may still be kept.
  Future<void> sync() async {
    final account = _account;
    if (account == null) return;
    await account.progress.flush();
    await account.listening.flush();
    await account.reading.flush();
    final removed = await account.downloads.checkAccess();
    if (removed.isNotEmpty && _account == account) {
      notice = 'No longer available to your account, so removed from this phone: ${removed.join(', ')}';
      notifyListeners();
    }
  }

  /// Ends the sign-in on the server and removes this account's tokens and copies.
  Future<void> signOut() async {
    final account = _account;
    if (account == null) return;
    await account.player.close();
    await account.progress.flush();
    await account.listening.flush();
    await account.reading.flush();
    final token = account.api.refreshToken;
    account.api.close();
    // Kept before it is tried, so that being killed or cut off can't lose it.
    await _revokeLater(account, token);
    // Signing in again waits for this, so that the folder isn't removed from under it.
    final closed = Completer<void>();
    _closing = closed.future;
    _account = null;
    onAccount?.call(null);
    try {
      _settings.write({..._settings.read(), 'car': null});
      _removeCarArt();
      await vault.delete(_sessionKey);
      await _revokePending();
      if ((await _revocations()).any((item) => item['refresh_token'] == token)) {
        notice =
            'Signed out on this phone. The server could not be reached to end the sign-in there; '
            'the app will try again when it is next opened.';
      }
      await account.close();
      if (account.directory.existsSync()) account.directory.deleteSync(recursive: true);
    } finally {
      closed.complete();
    }
    notifyListeners();
  }

  /// For a sign-in that stopped working without HTTPS ([ApiClient.doubt]): goes back to the
  /// sign-in screen. Copies and unsent places stay for when the same account signs in.
  Future<void> signInAgain() async {
    final account = _account;
    if (account == null) return;
    // It may still be good, so it is ended once the server can be told.
    await _revokeLater(account, account.api.refreshToken);
    await _leave(account, null);
  }

  /// The server ended the sign-in. Copies stay, out of reach until the same account signs
  /// in again, so that a book is not lost to a month without a connection.
  Future<void> _sessionEnded(Account account) => _leave(account, 'Your sign-in has ended. Sign in again.');

  Future<void> _leave(Account account, String? why) async {
    if (_account != account) return;
    final closed = Completer<void>();
    _closing = closed.future;
    _account = null;
    onAccount?.call(null);
    notice = why;
    try {
      _removeCarArt();
      await vault.delete(_sessionKey);
      await account.player.close();
      notifyListeners();
      await account.close();
    } finally {
      closed.complete();
    }
  }

  Future<List<Map<String, dynamic>>> _revocations() async {
    final kept = await vault.read(_revokeKey);
    if (kept == null) return [];
    try {
      return [for (final item in jsonDecode(kept) as List) item as Map<String, dynamic>];
    } on FormatException {
      return [];
    } on TypeError {
      return [];
    }
  }

  /// Changes the list as it is now, not as it was when something slow began.
  Future<void> _relist(List<Map<String, dynamic>> Function(List<Map<String, dynamic>>) change) {
    final done = (_listing ?? Future<void>.value()).then((_) async {
      final next = change(await _revocations());
      if (next.isEmpty) {
        await vault.delete(_revokeKey);
      } else {
        await vault.write(_revokeKey, jsonEncode(next));
      }
    });
    _listing = done.catchError((Object _) {});
    return done;
  }

  Future<void> _revokeLater(Account account, String token) => _relist(
    (list) => [
      ...list,
      {'server': account.server.toString(), 'refresh_token': token, 'proof': account.api.proof?.toJson()},
    ],
  );

  Future<void> _revokePending() async {
    try {
      for (final item in await _revocations()) {
        final proof = item['proof'] as Map<String, dynamic>?;
        final ended = await revokeSession(
          httpClient,
          ServerAddress.parse(item['server'] as String),
          item['refresh_token'] as String,
          proof: proof == null ? null : ServerProof.fromJson(proof),
        );
        if (ended) {
          await _relist(
            (list) => [
              for (final other in list)
                if (other['refresh_token'] != item['refresh_token']) other,
            ],
          );
        }
      }
    } on Exception {
      // The key store is unavailable. Tried again at the next start.
    }
  }
}
