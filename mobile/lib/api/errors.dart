/// What can go wrong when asking the server.
library;

/// The server answered, and said no.
class ApiException implements Exception {
  ApiException(this.status, this.code, this.message);
  final int status;

  /// The server's stable error code, such as `code_required`.
  final String code;
  final String message;

  @override
  String toString() => message;
}

/// The server could not be reached. Nothing is known about what it holds.
class Unreachable implements Exception {
  Unreachable([this.message = "The server can't be reached. Check your connection and try again."]);
  final String message;

  @override
  String toString() => message;
}

/// The sign-in is over: revoked, expired, or the account was turned off.
class SessionEnded extends ApiException {
  SessionEnded() : super(401, 'session_ended', 'Your sign-in has ended. Sign in again.');
}
